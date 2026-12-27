# ADR-0014 — Voice tracking : un élément normal, une session côté studio, un service côté serveur

[English](0014-voice-tracking.md) · **Français**

**Statut** : accepté (2026-09-21)

**Décisions** :
- **Un voice track est un élément de playlist ordinaire** (`Kind = Voicetrack`, fichier WAV, marqueurs posés) : cue-in / cue-out
  = rognage des silences (marges 150 / 250 ms), **segue = l'instant où le suivant démarre** (talk-over sur l'intro), et les
  marqueurs du précédent sont révisés (segue avancé à l'instant où la voix commence, fondu 2 s si elle coupe la fin, intro
  ramenée si la voix commence pendant l'intro). L'automation rejoue ainsi exactement ce que l'animateur a entendu, sans code
  spécial dans le moteur. `VoiceTrackPlanner` est pur et testé sur les cas limites (pas d'écoute préalable, suivant non lancé,
  silences, titres avec emoji).
- **La session tourne côté studio** (`VoiceTrackSession`, machine à états Idle → Previewing → Recording → RecordingWithNext →
  Done) derrière `IVoiceTrackAudio` (fin du précédent et début du suivant joués sur le bus d'écoute, jamais l'antenne) et
  `IVoiceRecorder` (micro → coupe-bas 80 Hz → gate → compresseur léger 3:1 → limiteur → WAV 24 bits, chaîne RT sans allocation,
  écriture disque sur un thread dédié via anneau SPSC). Le serveur Linux n'a pas de micro : il ne fait que recevoir.
- **Insertion dans la playlist en mémoire** : le précédent n'est remplacé par sa copie aux marqueurs révisés que s'il est encore
  `Queued` ; s'il est déjà préchargé dans un lecteur (`Loaded`), son instance et ses marqueurs sont conservés (le slot en garde la
  référence) et le VT s'insère après son segue d'origine, avec une note. Défaut trouvé et corrigé par la revue adversariale.
- **Côté serveur** (`VoiceTrackService`) : le WAV devient un `MediaItem` de la station (dossier `voicetracks/<code>/<aaaa>/<mm>/`,
  nom réservé atomiquement, auteur dans `Comment`, aucune migration) ; insertion dans une heure de log planifiée avec recalcul de
  l'heure (heure chargée refusée) ; le titre précédent en médiathèque n'est **pas** modifié par défaut (le VT modifie l'instance
  dans le log, pas le titre) ; purge des VT anciens et non référencés, limitée au dossier des VT (un dossier scanné en
  `Voicetrack` n'est jamais purgé). Le transport client → serveur (upload multipart) arrive avec l'API du jalon 11 ;
  en attendant, `LocalVoiceTrackStore` conserve la prise en local et `vt register` l'enregistre à la main.
- **Fenêtre** : gros compteur unique (reste avant le segue du précédent, puis durée de la prise), boutons ≥ 72 px avec raccourci
  (P écouter, R enregistrer, Espace suivant, S stop, Ctrl+R reprendre, Ctrl+S valider, Échap annuler), VU-mètre doublé du texte
  dBFS, gate et compression en toutes lettres, timeline à trois pistes, avertissements du plan en ambre. Ouverture par Ctrl+T
  depuis la playlist sur l'élément sélectionné et son suivant en attente.

**Alternatives écartées** : un « objet VT » spécial dans l'automation (double logique de mix) ; traiter la voix en post-production
(l'animateur doit entendre le rendu au moment de la prise) ; écrire le micro directement depuis le callback de capture (E/S sur
thread audio) ; enregistrer le VT dans le titre précédent en médiathèque (un VT est propre à une diffusion).

**Réalisé en orchestration multi-agents** : quatre chantiers parallèles sur des fichiers disjoints à partir d'un contrat commun
écrit d'abord (`VoiceTrackContracts.cs`), puis un relecteur adversarial par chantier ; les revues ont corrigé douze défauts
(fuites de périphériques, réentrance à la fermeture d'une fenêtre, purge trop large, course sur la réservation de fichier, etc.) et
ajouté les tests correspondants.

## Complément du 2026-09-23 — fenêtre refaite (« on comprend rien »), voix sur un ou deux éléments, onde en direct, réécoute

**Origine** : retour de l'exploitant sur le serveur d'essai : « Faut revoir complètement l'UI/UX de la page voice track, on comprend rien », puis « faudrait
juste une forme d'onde en direct et pouvoir le caler entre deux éléments voire un élément ». La fenêtre de septembre alignait deux blocs de
chiffres, sept boutons, un compteur dont le sens changeait et trois rectangles abstraits : rien ne disait quoi presser ni ce que les nombres
voulaient dire.

**Décisions** :
- **Déroulé guidé à la barre d'espace** (`VoiceTrackFlow`, règles pures) : bandeau « 1 DÉPART · 2 PARLER · 3 LANCER · 4 STOP · ÉCOUTER · VALIDER »
  (étape courante pleine, faites cochées), une phrase qui dit ce que fera la prochaine touche, un seul bouton principal qui change avec l'étape,
  puis quatre boutons de résultat (RÉÉCOUTER · REFAIRE · VALIDER · ANNULER). Espace = `Advance` (Idle → StartPreview → StartRecording → StartNext
  → Stop → réécoute) ; les raccourcis directs restent. Un compteur unique dont le libellé dit ce qu'il compte (« fin de A dans », « voix »,
  « intro restante », « prise »), ambre sous 3 s, rouge avec « vous parlez sur le chant ».
- **Ligne de temps à trois pistes sur un axe commun** (`VoiceTrackTimelineControl` + `VoiceTrackTimelineModel` testé sans interface) : la fin de A
  (moteur d'onde commun, marqueurs « enchaînement » / « fin », dessinée plus bas et éteinte là où elle baisse sous la voix), la voix, le début de
  B (fin d'intro marquée, fantôme tant qu'il n'est pas lancé), une seule tête de lecture. Après le STOP la même image est le résultat : la voix
  (par rapport à A) et le départ de B (dans la voix) se glissent à la souris ou par ±0,1 s ; `VoiceTrackPlanner.Revise` recale le plan sans
  refaire le rognage, `NextStartRange` / `PreviousPositionRange` bornent, un refus est expliqué en une phrase.
- **Vraie forme d'onde de la voix, en direct** : `VoiceRecorder.TakePeak()` fournit la crête réelle du signal traité depuis le dernier tic
  (fusion sans verrou sur le thread de capture) ; `VoiceLevelHistory` la range dans des colonnes de 20 ms au format de la base (octet, échelle
  racine carrée), gate noté par colonne ; le moteur d'onde commun la dessine comme un fichier analysé. Après le STOP, `WavPeakReader` recalcule
  des pics propres depuis le WAV quand il est lisible et correspond à la prise (la session de démonstration garde l'onde en direct).
- **Un ou deux éléments** : `IVoiceTrackSession.Previous` / `Next` nullables, `VoiceTrackPlanner.Build(previous?, next?)` (titre « VT : après A »
  / « VT : avant B », `PreviousCues` null sans précédent : rien n'est retouché à l'insertion), `VoiceTrackSession` ignore StartPreview sans
  précédent et StartNext sans suivant, `Playlist.InsertVoiceTrack` ne touche pas l'ancre sans PreviousCues, `InsertVoiceTrackBefore` pour
  insérer avant B en mémoire. Côté client : Ctrl+T ouvre « entre A et B » ou « après A » sans suivant en attente ; le menu contextuel de la
  playlist propose les trois ; « avant B » est ancré sur la ligne qui précède B (le serveur reçoit `PlaylistEntryIdBefore` = cette ligne et
  `PreviousCues` null, qu'il gère déjà) ; sans ancre (B en tête) l'insertion locale se fait avant B, en télécommande le VT est seulement
  enregistré en médiathèque (limite connue, API serveur inchangée).
- **Réécoute du résultat** (`IVoiceTrackReplay`, `VoiceTrackAudio`) : trois players sur le bus PFL chaînés par le segue comme l'automation (A
  depuis 3 s avant son enchaînement révisé avec son fondu, la voix armée sur ce segue, B armé sur le segue de la voix) ; `VoiceTrackSession.Audio`
  expose le bus pour que le ViewModel retrouve ces capacités ; la session de démonstration les simule.
- **Défaut latent corrigé** : au segue, le `Player` lance le suivant **et** entame le fondu de l'élément courant sur `FadeOutDuration`. Le VT
  portait un fondu de 300 ms : à l'antenne la voix aurait été coupée 300 ms après le départ de B. `VoiceTrackFadeOutMs` vaut désormais 0 (la
  voix continue jusqu'à son cue-out ; le rognage garde 250 ms de silence en queue, aucun clic) ; les tests du planificateur et de l'insertion
  le fixent.
- **Micro** : `VoiceMeterControl` mono à trois zones écrites (trop bas · bon · trop fort) plutôt que le vumètre stéréo des decks (deux barres,
  échelle chiffrée) ; puces GATE et COMP (celle-ci seulement quand elle agit) ; plus de dBFS dans la vue.
- **Vocabulaire** : enchaînement, début, fin d'intro, prise ; avertissements du planificateur réécrits en phrases avec quoi faire.

**Écarté** : arrêt automatique de la prise à la fin de A dans le cas « après A » (couperait l'animateur au milieu d'une phrase : la prise
s'arrête au STOP, le VT enchaîne à sa fin) ; normaliser l'onde de la voix au pic de la prise (elle rescalerait en direct et mentirait sur le
niveau : échelle 1:1, le vumètre confirme) ; réutiliser `WaveformEditor` en trois exemplaires (un axe, une tête, le ducking et les poignées
demandent un contrôle dédié sur le même moteur `WaveformSampler` / `WaveformGeometry`, comme l'éditeur de mix).

**Conséquences** : `VoiceTrackViewModel` réécrit (mêmes commandes, plus `Advance`, `ReplayResult`, `NudgeVoice`, `NudgeNext`, `MoveHandle`,
`SelectHandle` ; `AnchorEntryId` / `NextEntryId` remplacent `PreviousEntryId`), `MainViewModel.OpenVoiceTrack{,Between,Before,After}`,
`VoiceTrackAnchorId`, `InsertVoiceTrack(anchor, next, plan)` ; `App.VoiceTrackFactory` et `MainWindow.OpenVoiceTrack` nullables ; trois clés de
skin additives (`Brush.VT.Voice`, `.Voice.Envelope`, `.Ducked`). Tests : Radio.Tests VoiceTracking 54 (+9), Radio.Client.Tests VT 30 (dont le
rendu hors écran de la fenêtre dans les cinq états × chaque skin × les trois placements), contrastes des nouvelles clés.

## Complément du 2026-10-01 — refonte 2026-10, lot D (détail dans l'ADR-0022, complément lot D)
- **États lisibles** : badge PRÊT / ÉCOUTE / ENREGISTREMENT / TERMINÉ / ANNULÉ et sa phrase dans l'en-tête ; compteur en `TimeText`
  (« 0:08 », « 7.9 ») ; textes secondaires en secondes françaises (« voix de 7,9 s après rognage ») ; puces du micro « Silence / Voix détectée »
  et « Compression −1,8 dB ».
- **Touches au sens commun** : M ouvre le micro, F12 = STOP, Retour arrière = nouvelle prise, Ctrl+S valide, 1 / 2 choisissent la poignée et
  ← → la calent (0,1 s ; Maj 1 s ; Ctrl 0,01 s) ; R, S, Ctrl+R et Maj+← ne sont plus pris. `VoiceTrackKeyRouting` : Espace → déroulé, flèches
  → poignée choisie (`NudgeSelectedCommand`), Alt ou combinaisons inconnues → laissées à la fenêtre.
- Résultat « ◁ Réécouter · ↺ Nouvelle prise · ✓ Valider (seul vert) · Annuler » ; confirmations nommées (« Abandonner l'enregistrement en
  cours ? », « Abandonner la prise sans la valider ? »).

## Complément du 2026-10-01 (2) — voice track libre : avant, après ou pendant un élément, avec gestion du son

**Origine** : l'exploitant, qui migre depuis mAirList : « L'idée serait que les gens puissent faire du voicetrack libre dans la programmation, ils
rajoutent ce qu'ils veulent avant, après ou pendant avec une gestion du son ». Jusqu'ici une voix se posait seulement entre deux éléments de la
playlist d'antenne (Ctrl+T), jamais dans une heure planifiée à l'avance, jamais par-dessus un titre, et rien ne réglait le son.

**Décisions** :
- **Avant / après : toujours un élément ordinaire.** La voix « avant B » ou « après A » reste une ligne `Voicetrack` posée par
  `VoiceTrackPlanner` (rognage, segue = départ du suivant, marqueurs révisés du précédent), dans la playlist d'antenne comme dans une heure
  planifiée. Elle porte deux réglages de son : le **gain de la voix** (marqueur `GainDb` du VT, −12 à +12 dB, `VoiceTrackPlanner.WithSound`)
  et la **baisse de ce qui joue sous elle** (`VoiceDuckDto` sur la ligne du VT : profondeur 0 à −30 dB, défaut −12 ; descente 400 ms ;
  remontée 800 ms ; 0 dB = comportement d'avant). Le point de talk-over reste celui du calage (poignées de la fenêtre). Les marqueurs
  existants ne savaient pas l'exprimer (le fondu de segue mène au silence, le fondu d'entrée part du silence) : la baisse des voisins réutilise
  l'enveloppe de la voix posée, calculée par le moteur à partir du VT, rien n'est écrit sur les voisins.
- **Pendant : une voix posée, rattachée à sa ligne hôte.** C'est le seul cas qui revient sur « pas d'objet VT spécial dans l'automation » :
  une voix par-dessus un titre ne peut pas être une ligne (elle n'a pas de place dans l'enchaînement, ne doit prendre aucun temps d'antenne,
  doit partir à l'échantillon près au milieu de l'hôte et le baisser). Le refus de septembre visait une **seconde logique de mix** ; il n'y en
  a pas : la voix posée réutilise le mécanisme du segue (un player armé, démarré par le thread audio de l'hôte au bon échantillon) et une
  enveloppe de gain du player. `VoiceOverlayDto` sur la ligne (playlist et log) : le voice track (copie figée, `MediaItemId`), son début et sa
  fin audibles, le **décalage depuis le cue-in de l'hôte**, la baisse (dB), la descente, la remontée, le gain de la voix. Une seule voix
  posée par ligne (deux voix sur un même titre : l'une avant ou après). Une commande ou un voice track ne portent pas de voix.
- **Moteur** (`Radio.Audio`) : enveloppe de baisse dans `Player` (multiplie le gain, indépendante des fondus et du fader, rampe en S,
  remise à l'unité à chaque départ), commande `RampGain(cible, durée)`, et `OverlayCue` (immuable, publiée par référence comme `ArmNext`)
  déclenchée par la position de l'hôte : descente à (voix − descente), départ de la voix à l'échantillon près (même bus, second passage du
  bus comme pour un segue), remontée à la fin de la voix, ou extinction (`ReleaseToSilence`) qui termine le player comme un fondu et remplace
  son fondu de segue. Deux cues par player : `ArmOverlay` (sa voix) et `ArmDuck` (baisse sous un VT voisin). Contrat temps réel tenu :
  aucune allocation (test à 0 octet traversant descente, voix, remontée, extinction et `RampGain`), aucun verrou.
- **Automation** : réserve de players de voix créée à la demande, par bus (au plus un par player d'antenne, plus un pour une voix qui finit
  seule), **préchargée avec l'hôte** ; la cue est armée sur le player de l'hôte, ses positions comptent depuis le départ de la lecture
  (reprise en cours d'élément comprise). Baisse des voisins d'un VT recalculée à chaque tour en AUTO, sans allocation : le précédent armé sur
  un VT qui baisse descend avant la voix, ne fond plus à son segue, reste sous la voix et s'éteint au départ du suivant du VT (à la fin de la
  voix sans suivant lancé dessous) ; le suivant lancé par le segue du VT part baissé et remonte à la fin de la voix.
- **Cas limites, règles retenues** (chacune testée sur le vrai moteur en simulation déterministe) :
  - hôte arrêté, sauté, coupé en fondu, PLAY NEXT, heure fixe : la cue est désarmée (une voix pas encore partie ne part plus, même pendant
    le fondu de l'hôte) et une voix qui parle est coupée en **300 ms** ; un hôte qui fond garde sa baisse (pas de remontée pendant un fondu) ;
  - **voix plus longue que ce qui reste de l'hôte** : elle continue seule après le départ du suivant, qui n'est **pas** baissé (il n'a rien
    demandé) ; la fenêtre le dit (« La voix dépasse la fin de « X » de 2,3 s : elle continue seule sur le suivant, qui n'est pas baissé. ») ;
  - suivant lancé à la main pendant un VT qui baisse : il part à son niveau (la voix qui justifiait la baisse est coupée) ;
  - fichier de voix manquant ou illisible, aucun player de voix libre : incident, l'hôte passe sans baisse ;
  - reprise après l'instant de la voix : incident « reprise », la voix ne passe pas ; avant : elle part à sa place ; pause : elle se fige
    avec l'hôte ;
  - modification à chaud (`AutomationEngine.UpdateOverlay`) : en attente ou préchargée, la voix est rechargée ; à l'antenne, acceptée tant
    qu'elle n'est pas partie et que la descente n'a pas commencé ; une voix qui parle ne se déplace plus, elle se retire (coupée en 300 ms,
    l'hôte remonte) ;
  - **temps d'antenne** : une voix posée n'en ajoute aucun (`AirTime`, backtiming et durée de l'heure inchangés) ; un VT avant / après en
    ajoute comme avant ;
  - **as-run** : `OverlayEvent` (départ, fin, coupure), séparé de `EntryEvent` : la voix ne change ni le titre à l'antenne (now-playing,
    encodeurs) ni les déclencheurs « début d'élément » ; serveur et poste l'écrivent comme une ligne `Voicetrack` rattachée à l'hôte ;
  - recyclage d'un élément joué : la copie part sans sa voix posée (propre à cette diffusion), un VT garde son réglage de baisse.
- **Défaut latent corrigé** : la copie d'un précédent aux marqueurs révisés (`InsertVoiceTrack`) perdait son origine, son heure de log et son
  écran, et le plan perdait l'origine « insertion à la main » du VT ; tous les champs sont maintenant copiés.

- **Serveur (contrat 1.6, ajouts compatibles)** : colonnes de la voix posée et de la baisse sur `LogEntries` et `PlaylistEntries`
  (migration MariaDB `VoiceOverlay` ; SQLite des tests par `EnsureCreated`, comme les autres), copiées du log vers la playlist au
  chargement de l'heure et relues au redémarrage. `PUT` / `DELETE S/log/entries/{id}/overlay` : le voice track (`mediaItemId`, enregistré
  seul par `POST S/voicetracks`) fait foi pour le chemin, le titre et la durée (jamais le chemin du poste) ; heure chargée refusée (409, la
  voix se pose alors dans la playlist par `SetOverlay`), ligne d'un écran intégré, commande ou VT refusées ; pas de recalcul (aucun temps
  d'antenne), l'heure passe « modifiée à la main » avec une note. `POST S/voicetracks` gagne `logEntryIdAfter` / `playlistEntryIdAfter`
  (voix avant une ligne, même quand elle ouvre l'heure : le VT reprend son heure fixe ou souple, la ligne enchaîne sous la voix ; la limite
  « avant B en tête » du complément du 2026-09-23 tombe) et `duck`. Rôle **animateur** pour tout cela, comme le voice tracking qui insérait
  déjà dans une heure planifiée ; l'édition générale du log reste au programmateur. Une ligne déplacée garde sa voix, une ligne remplacée la
  perd (note « voix posée retirée ») ; la purge garde les voice tracks posés. CLI : `vt register … --before-log <ligne>` et
  `--over-log <ligne> --at <s>`. As-run : `OverlayEvent.ToAsRun`, commun au serveur et au poste.
- **Défaut latent corrigé côté serveur** : l'insertion d'un VT dans une heure planifiée ne la marquait pas « modifiée à la main » (une
  génération « conserver les heures modifiées » pouvait l'écraser) et ne tenait pas l'audit (version, auteur, poste) ; la copie de la ligne
  précédente perdait son écran.
- **Poste** : clic droit « Voice track avant… », « Voice track après… », « Voice track pendant… » dans la Programmation (heure planifiée non
  chargée, hors ligne d'écran) et dans la playlist d'antenne (élément en attente). Avant / après rouvrent la fenêtre de voice track existante
  sur la ligne seule (voix « avant B » / « après A »), qui gagne un bouton « Son » (gain de la voix, baisse sous la voix) à côté de « Valider » ; pendant
  ouvre une fenêtre propre (`VoiceOverWindow`) qui reprend la grammaire de la ligne de temps du voice track : piste « Élément » (onde réelle,
  dessinée plus bas et éteinte là où elle baisse, rampes tracées) et piste « Voix », glisser ou ± 0,1 s. La prise se fait sur la même
  session audio : l'élément en PFL, baissé en direct quand le micro s'ouvre (`IVoiceMonitorDuck`), pour que l'animateur entende ce que
  l'auditeur entendra ; la réécoute rejoue le résultat sur le PFL avec la même enveloppe (`IVoiceOverReplay`). « Importer un fichier »
  (WAV) remplace la prise ; un fichier importé n'est jamais supprimé par Annuler. La voix est d'abord déposée comme voice track (une seule
  fois, même si la pose est refusée puis revalidée), puis posée par `PUT …/overlay` ou la commande `SetOverlay`. Sous la ligne hôte, badge
  « 🎙 voix 0:12 à 1:30 · −12 dB » (détail en infobulle), « Modifier… » et « Retirer… » (confirmation qui nomme l'élément) ; une ligne VT
  avec baisse porte la puce « dessous −12 dB ». Démonstration : magasin de log local et session simulée sans micro.

**Écarté** : une voix posée comme ligne de durée nulle (elle aurait déclenché le suivant, l'ordre aurait dû porter une position dans le
temps) ; baisser le suivant quand une voix déborde de son hôte ; plusieurs voix par ligne (chevauchements et enveloppes composées pour un besoin
rare) ; lancer la baisse depuis la boucle du moteur (20 ms de gigue : la descente doit finir pile à la voix) ; écrire la baisse des voisins
sur leurs lignes (elle dépend du VT, qui peut être retiré ou déplacé).

## Complément du 2026-11-02 — voix préparées à l'avance : prévoir, lister, remplir (contrat 1.13, serveur)

**Origine** : l'exploitant veut que l'animateur prépare ses voix dans la Programmation plutôt qu'en direct. Depuis le 2026-10-01, une voix
libre se pose avant, après ou pendant une ligne d'une heure planifiée, mais rien ne permettait de **prévoir** où vont les voix, de **lister**
ce qu'il reste à enregistrer, ni de **remplir** une place prévue en la gardant.

**Décisions** :
- **Prévoir : un créneau d'horloge « Voice track »** (`ClockSlotKind.VoiceTrack` = 8, ajouté en fin d'enum), avec un libellé facultatif et
  une durée prévue (`ClockSlot.DurationMs`, 1 s à 10 min, 20 s par défaut). Liste principale seulement (refusé dans une horloge d'écran).
- **Représentation : une ligne de log « emplacement »**, `Kind = Voicetrack` sans média, marquée par une colonne `LogEntries.VoiceSlotMs` (la
  durée prévue). L'absence de média et le kind ne suffisaient pas : une fois remplie, la ligne doit rester un emplacement (pour être
  réenregistrée ou vidée, et listée comme telle, à côté des voix libres et d'un voice track tiré d'une catégorie « VT »), et vidée elle doit
  retrouver sa durée prévue. Migration MariaDB `VoiceSlots` (SQLite des tests par `EnsureCreated`) : `ClockSlots.DurationMs`,
  `LogEntries.VoiceSlotMs` et la révision du précédent (`VoiceSlotPrevEntryId`, `VoiceSlotPrevSegueMs`, `VoiceSlotPrevFadeOutMs`,
  `VoiceSlotPrevIntroEndMs`). Le libellé est dans `SourceLabel` ; l'auteur et la date restent sur le voice track (« VT par … », date d'ajout),
  comme pour toute voix (aucune entité dédiée).
- **Génération** : l'emplacement vide (« Voice track à enregistrer » ou son libellé, chemin vide) prend sa durée prévue dans le minutage de
  l'heure ; le remplissage qui le précède la réserve ; il reprend l'heure fixe du créneau comme un élément.
- **Remplir à la même place** (`VoiceTrackService.FillSlotAsync`, `POST S/voicetracks` avec `logEntryIdSlot`, ou `PUT
  S/log/entries/{id}/voicetrack` avec un voice track déjà déposé) : la ligne de l'emplacement devient la copie figée du voice track (même
  identifiant, même position, même heure fixe). Le précédent est révisé exactement comme pour une voix libre « après A » (segue, fondu, fin
  d'intro ramenée) ; il s'agit de la ligne qui **s'entend** juste avant dans la même heure (ni commande, ni emplacement vide). Ses
  marqueurs d'avant sont gardés sur l'emplacement : **réenregistrer** les restaure avant d'appliquer la nouvelle révision (sinon les prises
  successives avanceraient le segue de proche en proche), **vider** (`DELETE`) les restaure et rend la durée prévue. La prise remplacée ou
  retirée n'est plus référencée : la purge existante la retire après sa rétention. Une prise qui vise un emplacement est vérifiée avant
  d'écrire le fichier (aucun orphelin pour un refus prévisible). L'heure est recalculée (écrans compris) et auditée, mais pas marquée
  « modifiée à la main » : sa structure reste celle de l'horloge, et c'est la voix enregistrée qui la protège (ci-dessous).
- **Antenne : retrait au chargement de l'heure, pas de saut par l'automation.** Un emplacement encore vide quand l'heure entre dans la
  playlist (`LogLoader`, 15 min avant) n'y entre pas : ligne de log en état 3 (« sautée »), heure fixe ou top implicite reportés sur la ligne
  suivante, départs suivants avancés de la durée prévue jusqu'à la prochaine heure imposée, incident `voicetrack` « voice track non
  enregistrée : 07:12, après « Titre » (libellé) », qui ne fait jamais échouer le chargement. C'est l'endroit le plus sûr : le moteur temps
  réel ne voit que des lignes jouables (aucun cas particulier, aucune allocation ni logique de mix en plus, pas d'objet VT : la décision de
  septembre tient), le backtiming et le poste ne montrent jamais une ligne sans fichier, et rien n'échoue au préchargement. L'heure est plus
  courte de la durée prévue : le bouche-trou avant l'heure fixe suivante la couvre comme pour toute heure courte. Une fois l'heure chargée,
  la voix se pose dans la playlist (voix libre), comme avant.
- **Régénération** : constat, une voix libre n'était protégée que par l'option « conserver les heures modifiées à la main » (une génération
  sans l'option, ou « Régénérer cette heure », l'effaçait). Désormais une heure qui porte **une voix enregistrée** (emplacement rempli, voix
  libre, voix posée) n'est **jamais** écrasée, quelle que soit l'option ; le rapport dit pourquoi (`HourLocked`, info, « Cette heure contient
  une voix enregistrée (1 emplacement rempli) : elle a été conservée telle quelle », conseil : vider ou retirer les voix pour la régénérer).
  Une heure aux seuls emplacements vides se régénère normalement.
- **Lire** (`VoiceTrackScheduleService`, `GET S/log/voicetracks`, 14 jours au plus) : heure par heure, emplacements vides et remplis, voix
  libres, voix posées ; position, départ prévu, libellé, état, auteur et date, durée ; précédent et suivant qui s'entendent (à travers les
  heures contiguës), avec leurs marqueurs — pour le précédent d'un emplacement rempli, ceux d'avant la prise ; totaux par heure, jour et
  période ; heures chargées, commencées ou passées non modifiables (le remplissage et le vidage les refusent aussi, 409).
- **Droits** : constat, l'animateur (Host) pouvait déjà déposer un voice track, l'insérer avant / après une ligne d'une heure planifiée et
  poser ou retirer une voix pendant une ligne ; tout le reste de l'édition du log était au programmateur. On garde cette ligne : l'animateur
  lit les voix (comme tout observateur), remplit et vide les emplacements, pose des voix libres, sur ses stations ; retirer une ligne (même
  une voix libre ou un emplacement), remplacer, déplacer, insérer, générer, régénérer, importer et les horloges restent au programmateur.
- **Administration web** : page « Voice tracks » (groupe « Programmation »), lecture seule pour tout compte connecté : 7 prochains jours,
  voix à enregistrer par jour et par heure, emplacements vides avec le précédent et le suivant. L'enregistrement se fait au poste.
- **CLI** : `program vt <station> [--date] [--days]`, `vt register … --slot <ligne>`, `vt clear <station> <ligne>`.

**Écarté** : un drapeau sans colonne (absence de média + kind : un emplacement rempli redevenait une voix libre, et sa durée prévue se
perdait) ; détourner des colonnes existantes (`MaxItems`, colonnes de voix posée) pour la durée ou la révision du précédent ; sauter
l'emplacement dans l'automation (cas particulier temps réel, ligne sans fichier en playlist, préchargement en échec, backtiming faux) ;
relire les marqueurs du précédent en médiathèque pour les restaurer (faux si l'élément a changé depuis la génération, impossible pour une
ligne hors médiathèque) ; protéger une heure remplie par « modifiée à la main » (un emplacement vidé l'aurait laissée protégée, et l'option
pouvait être décochée).

**Limites connues** : une voix en tête d'heure ne révise pas la fin de l'heure précédente (le contexte la montre, la révision ne traverse
pas les heures) ; deux emplacements qui se suivent se remplissent dans l'ordre (le second se cale sur le premier rempli) ; vider ou
réenregistrer restaure le précédent révisé par cet emplacement, même s'il a été retouché depuis par un autre ; un poste 1.12 affiche un
emplacement comme une ligne voice track sans fichier et ne le remplit pas.

**Conséquences** : contrat 1.13 (ajouts facultatifs : `ClockSlotDto.durationMs`, `LogEntryDto.voiceSlotMs`, `RegisterVoiceTrackRequest.logEntryIdSlot`,
`VoiceSlotFillRequest`, `VoiceTrackSchedule*Dto`, points d'entrée `GET S/log/voicetracks`, `PUT` / `DELETE S/log/entries/{id}/voicetrack`) ;
`LogLoader` reçoit l'émetteur d'incidents du service d'antenne ; `Radio.Client.Core` gagne `ILogStore.GetVoiceTrackScheduleAsync` /
`FillVoiceSlotAsync` / `ClearVoiceSlotAsync` et `IVoiceTrackStore.CommitToSlotAsync` (implémentations par défaut, API implémentée).
Tests : `VoiceSlotServiceTests`, `VoiceSlotApiTests`, `VoiceTracksAdminPageTests`, migration MariaDB vérifiée.
Le poste (Programmation : prévoir, liste des voix, enregistrer sur un emplacement) est l'étape suivante, côté poste.
