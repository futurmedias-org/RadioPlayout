# ADR-0008 — Automation partagée, verrou d'antenne à bail, reprise par le serveur

[English](0008-automation-partagee-et-verrou-antenne.md) · **Français**

**Statut** : accepté (2026-09-21)

**Décisions** :
- L'automation (playlist, backtiming, AUTO / ASSIST / LIVE, heures fixes, reprise) vit dans un projet
  partagé `Radio.Automation`, utilisé tel quel par le serveur (`StationPlayoutService`) et par le client
  en studio local (`ClientSession`). Même logique des deux côtés : la bascule serveur ↔ studio ne change
  pas le comportement d'antenne (même raisonnement que l'ADR-0001 pour le moteur audio).
- Le verrou d'antenne est une ligne par station en base (`AirLocks`), avec bail renouvelé par heartbeat
  et jeton de concurrence. **Le serveur est le détenteur par défaut** : un studio lui prend l'antenne sans
  formalité (le serveur passe en veille chaude avec fondu). Prendre l'antenne à un *autre* studio exige
  la prise forcée (rôle admin, tracée en incident).
- Bail client 5 s par défaut : sans heartbeat pendant 5 s, le serveur reprend l'antenne à l'heure courante
  avec fondu d'entrée (mesuré 1,2 s après la disparition du client en test, bail réduit à 1 s). Une seule
  antenne à la fois : si le studio revient, il apprend au heartbeat suivant qu'il a perdu la main et coupe
  son son local.
- La perte de la base ne relâche jamais le verrou et n'arrête jamais l'automation : la playlist est en
  mémoire, les écritures (playlist, as-run, incidents) passent par `DurableWriter` (file rejouée au retour).
- `ResumeAtCurrentTime` : les éléments dont l'heure projetée est passée sont sautés, l'élément théoriquement
  à l'antenne démarre à sa position écoulée. Une heure fixe dépassée de plus que sa propre durée n'est pas
  jouée en retard : elle est sautée et signalée. Avant la première commande (PlayNext / Resume), le moteur
  est passif : c'est la reprise qui décide quoi sauter, pas un tick de l'horloge.
- Auto float (backtiming), dans les deux sens : un élément flottant qui déborderait sur une heure fixe de
  plus de 50 % de sa durée est déplacé après elle ; en dessous, il sera coupé et le conflit est annoncé à
  l'avance. Un trou avant une heure fixe est comblé par les éléments flottants qui la suivent et qui
  tiennent entièrement dedans (jamais une heure fixe jouée en avance). Un élément déjà lancé n'est jamais
  déplacé. Le trou résiduel reste un conflit affiché.

**Alternatives écartées** : verrou en mémoire du serveur (perdu au redémarrage, invisible des autres
postes) ; heartbeat WebSocket seul (le bail en base survit à un redémarrage du serveur et se lit depuis
n'importe quel poste) ; démarrage anticipé d'une heure fixe pour combler un trou (un flash à 59:40 est
pire qu'un silence de 20 s couvert par l'anti-silence du jalon 10).

## Complément du 2026-09-22 (station pilote)
- **STOP / FADE d'un deck** ne faisaient qu'effacer le deck côté client : relié à une antenne, l'état revenait du serveur et le bouton
  semblait refusé (retour de l'exploitant en ASSIST). Ajout de `AutomationEngine.StopEntry(id)` / `FadeEntry(id, fondu)` (cette ligne seulement,
  sans effet si elle n'est pas à l'antenne), des commandes API `StopEntry` / `FadeEntry` (auditées, refusées si la ligne n'est pas à
  l'antenne) et de `IAirController.StopEntryAsync` / `FadeEntryAsync` (télécommande → API, studio local → moteur local). En ASSIST / LIVE
  rien ne repart après un STOP ; en AUTO la règle habituelle après une coupure s'applique. STOP / FADE généraux inchangés.
- **Slot fantôme** (relecture croisée du 2026-09-22) : un STOP ou FADE reçu avant que le thread audio ait confirmé le départ (lecteur en
  chargement, fichier lent) n'aurait jamais produit d'événement `PlayerStopped` : la ligne restait « à l'antenne » à 0:00, le lecteur perdu,
  la reprise après trou impossible en AUTO. `CutSlot` termine immédiatement un slot dont le lecteur ne joue pas encore (événement `Cut`,
  slot libéré) ; utilisé par STOP / FADE général et par ligne. Test avec un décodeur dont l'ouverture bloque 700 ms.

## Complément du 2026-09-23 (station pilote : « j'ai la playlist depuis minuit »)
- **Rétention des lignes jouées** : la playlist vivante ne garde que l'heure locale en cours (fuseau de la station ; `PlaylistRetention.HourStartUtc`
  soustrait le temps écoulé depuis le début de l'heure locale, donc insensible aux heures ambiguës du changement d'heure et juste pour les
  décalages non entiers). Règle partagée `Radio.Automation.PlaylistRetention.Apply` : retire les lignes terminées (jouées, sautées, en erreur)
  dont la fin — sinon le départ, sinon l'heure planifiée ; sans aucun horodatage : ancienne — précède le début de l'heure, puis borne les
  lignes terminées restantes à 40 (constante `DefaultMaxPlayed`, option `PlayedRetention` du service ; pas d'option CLI : le besoin exprimé
  est « l'heure », pas une durée). Jamais une ligne à l'antenne, préchargée ou en attente (`Playlist.RemovePlayed` filtre sur `IsDone`).
  Le serveur l'applique dans la boucle de l'arbitre (une fois par minute, `StationPlayoutService.PrunePlayed`), le studio local dans la
  boucle de heartbeat de `ClientSession` (même période, fuseau du poste) : même comportement des deux côtés, comme le reste de l'automation.
- **Persistance** : `PlaylistStore` supprime désormais de `PlaylistEntries` toute ligne disparue de la mémoire, terminée ou non (avant : les
  terminées étaient gardées, et `LoadAsync` en rechargeait les 50 dernières — la purge aurait ressuscité l'heure précédente au redémarrage).
  Rien d'autre ne lit les lignes terminées de `PlaylistEntries` : le reporting et les compteurs passent par l'as-run et `MediaItem`
  (`SchedulingService` ne lit que les lignes en attente ; la purge des voice tracks regarde aussi `LogEntries`). Au redémarrage, les 50
  dernières lignes terminées encore en base sont rechargées puis réduites à l'heure courante dans la minute. Pour que cette première
  purge les supprime bien de la base, `LoadAsync` amorce le diff de persistance avec l'état lu (position et empreinte de chaque ligne
  rechargée) : une ligne rechargée puis disparue est détectée comme les autres, et une ligne rechargée telle quelle n'est pas réécrite.
  Les lignes terminées au-delà de cette fenêtre de 50 ne seraient jamais rechargées, donc jamais vues par le diff : `LoadAsync` les
  supprime au passage (nettoyage unique des fuites antérieures sur le serveur d'essai).
- **Commandes explicites** : `ClearPlayed` (rôle animateur, sans confirmation, l'as-run garde tout) et `ClearPending` (`Playlist.ClearPending`,
  rôle programmateur car vider la suite engage la grille ; acceptée en AUTO avec le message « playlist vide : la catégorie de secours prendra
  le relais » plutôt que refusée : l'anti-silence de l'ADR-0015 est justement là pour ça). Auditées ; acceptées quand un studio tient
  l'antenne (édition de playlist, comme Remove / Recycle). Client : `IAirController.ClearPlayedAsync / ClearPendingAsync` (membres par défaut
  « indisponible » pour les anciens contrôleurs et doubles de test), boutons « Retirer les joués » / « Vider la playlist… » et menu clic droit
  de la playlist ; en démonstration, appliquées localement.
- **Écarté** : une rétention en durée (« les 60 dernières minutes ») — l'opérateur raisonne par heure de grille, comme mAirList ; garder les
  lignes terminées en base « au cas où » — elles ne servent à rien et reviendraient à l'écran.

## Complément du 2026-09-27 (station pilote : tops horaires sautés, en retard ou en avance) — renvoi

Détail et tests dans le **complément de l'ADR-0011 du 2026-09-27** (« Heures fixes et insertion de l'heure »). Ce qui change ici :
- **Auto float retiré** (dans les deux sens) : le backtiming ne déplace plus rien autour d'une heure fixe ; il annonce ce qui ne démarrera
  pas avant elle. Un trou avant l'heure fixe est comblé par un bouche-trou (comblages courts, musique de l'heure, secours : complément
  ADR-0011 du 2026-09-29), coupé en fondu à l'heure ; les
  restes encore devant elle à l'heure sont sautés (les insertions à la main passent après). L'alternative écartée plus haut (jamais une
  heure fixe jouée en avance) tient toujours.
- **Reprise à l'heure courante** (`ResumeAtCurrentTime`, donc aussi la reprise de secours de la sécurité d'antenne et la reprise du serveur
  après perte du client) : une heure fixe déjà due fait foi (ce qui la précède est traité comme à son départ, l'antenne reprend dans elle ou
  après elle) ; une heure fixe ou souple encore à venir n'est **jamais** démarrée : le moteur attend son heure (préchargement, bouche-trou,
  départ à l'heure exacte). La reprise de secours du 25/09 lançait le top de 20:00 à 19:59:53.

## Complément du 2026-10-01 — AUTO verrouille le transport, 2026-10 (demande de l'exploitant, poste 0.3.1)

- **Constat** (l'exploitant) : « AUTO = on désactive PLAY NEXT, FADE et STOP (même sur player A / B), mesure de sécurité. » En AUTO, l'automation
  tient l'antenne seule ; un Espace, un F12 ou un fader fermé par mégarde coupait le titre en cours. Pour agir, l'animateur passe d'abord
  en ASSIST ou LIVE (Ctrl+2 / Ctrl+3, inchangés).
- **Règle partagée** `Radio.Automation.AutoTransportLock` : en AUTO, les commandes publiques de transport `PlayNext`, `Fade`, `Stop`,
  `StopEntry`, `FadeEntry`, `Pause`, `Unpause`, `Resume` (reprise à l'heure courante : elle coupe le lecteur en cours pour repartir
  ailleurs) et `PlayNow` sont refusées avec « Refusé en AUTO (sécurité) : passez en ASSIST ou LIVE ». Tout le reste passe en AUTO : mode,
  `MakeNext`, `Remove`, `Move`, `Insert`, `Recycle`, `SetCues`, `SkipNext`, `ClearPlayed`, `ClearPending`, `LoadNextHour`.
- **Serveur** (`AirCommands.ApplyAsync`, après le refus « studio qui tient l'antenne ») : la règle s'applique à toute commande d'antenne de
  l'API, donc aussi à un poste d'une ancienne version ou à un appel direct. Chaque refus de transport est audité (`air.<commande>`, échec),
  PLAY NEXT et FADE compris ; acceptés, ces deux-là ne le sont toujours pas (trop fréquents en ASSIST).
- **Studio local** (`LocalAirController`) : même règle sur le moteur local, même phrase.
- **Poste** : en AUTO, PLAY NEXT, FADE, STOP, ON (bouton de la ligne, clic droit) et, sur chaque deck, PLAY, PAUSE / REPRENDRE, FADE et STOP
  sont désactivés (style désactivé du socle, STOP neutre et non rouge éteint), avec l'infobulle et une ligne d'aide sous les decks
  « Désactivé en AUTO (sécurité) : passez en ASSIST (Ctrl+2) ou LIVE (Ctrl+3) ». Les touches Espace, F10, F12 et Ctrl+Entrée (et leurs
  gestes remappés) passent par des commandes de touche toujours branchées quand le poste tient l'antenne : en AUTO, rien ne part et la
  phrase s'écrit dans la dernière information (pas de boîte de dialogue). ON est verrouillé comme PLAY NEXT : il coupe le titre en cours de
  la même façon. Restent actifs : PFL, cartwall et STOP CARTS, modes, Jouer ensuite, Retirer, Recycler, Monter / Descendre, Charger l'heure
  suivante, Retirer les joués, Vider la playlist (avec sa confirmation), cue, mix, voice track. Le passage en ASSIST / LIVE réactive tout
  dès que le mode arrive (aussitôt en démonstration et en studio local, au retour de l'état du serveur en télécommande).
- **Console DHD** (`ConsoleService`) : en AUTO, les règles de transport (PLAY d'un deck et son STOP / FADE de relâchement, PLAY NEXT, FADE,
  STOP ; `ConsoleRule.IsTransport`) sont ignorées et journalisées (« Console : « Fader 1 ouvert » ignoré en AUTO — activé → Deck A :
  PLAY … ») ; PFL, cartwall, modes et déclencheur serveur restent actifs.
- **Ce qui n'est pas verrouillé** : le moteur lui-même. L'enchaînement au point de mix, les heures fixes, le bouche-trou, la reprise de
  secours de la sécurité d'antenne (`ServerAirSafetyActions.PlayNext / Resume`), la reprise du serveur après perte du client
  (`StationPlayoutService`), les listes d'actions programmées (`ServerActionHost` : PlayNext, Fade, Stop d'un événement ou d'un déclencheur,
  y compris le déclencheur serveur de la console) appellent `AutomationEngine` directement, jamais `AirCommands`. L'AUTO simulé de la
  démonstration enchaîne aussi par un chemin interne.
- **Limite connue** : une antenne mise en pause en ASSIST puis passée en AUTO reste en pause (REPRENDRE est verrouillé comme PAUSE) ; repasser
  en ASSIST pour reprendre.
- **Écarté** : verrouiller dans le moteur (bloquerait la sécurité d'antenne, les heures fixes et les actions programmées) ; une confirmation
  « Couper l'antenne en AUTO ? » (un dialogue de plus sur le chemin d'antenne, et l'Espace d'un réflexe la validerait) ; laisser ON actif
  (même effet qu'un PLAY NEXT : le titre en cours part en fondu) ; laisser REPRENDRE actif (demandé verrouillé avec PAUSE) ; changer les
  touches de mode.
- **Tests** : `AutoTransportLockTests` (règle partagée ; le moteur obéit en AUTO aux chemins internes), `ApiServerTests` (chaque commande
  refusée en AUTO, acceptée en ASSIST / LIVE, refus audités), `AutoTransportLockViewModelTests`, `LocalAirControllerAutoLockTests`,
  `DeckTests`, `DeskFeaturesTests`, `ConsoleServiceTests` / `MainViewModelConsoleActionsTests`, fumée `AutoTransportLockSmokeTests`
  (antenne en AUTO, 1600 × 900, Studio Dark, PNG « antenne-auto-verrou-1600x900.png »).

## Complément du 2026-10-03 — un redémarrage ne saute plus le titre à l'antenne (avant la bêta de production)

- **Constat** (serveur d'essai, 01/10) : chaque redémarrage de `radio-server` (`apt-get install --reinstall` dont le postinst relance l'unité,
  `systemctl restart`, plantage relancé par systemd) sautait le titre à l'antenne. « Zaoui – Toxic et Chic » jouait, 1:53 restantes ; après
  le redémarrage le serveur a lancé le suivant, « Måneskin – Beggin' » ; un second redémarrage 15 s plus tard a sauté « Beggin' » pour
  « MONSTA X – heal ». Deux titres perdus et un trou de 4:47 avant l'heure fixe de 19:45:00, comblé par le bouche-trou.
- **Cause** : `PlaylistStore.LoadAsync` marquait la ligne laissée « à l'antenne » (`Playing`) par l'arrêt comme jouée (« interrompu
  (redemarrage) ») ; la reprise à l'heure courante projetait alors la suite depuis maintenant et lançait la ligne suivante à son début.
  La ligne interrompue n'avait en plus **aucune** ligne d'as-run (elle était écrite à sa fin, qui n'arrivait jamais).
- **Décisions**
  - **État persisté à chaque transition, robuste à l'arrêt brutal.** Deux colonnes facultatives sur `PlaylistEntries` (migration
    `AirResume`) : `AirAnchorUtc`, instant où le cue-in de la ligne à l'antenne aurait été entendu (départ réel horodaté par le thread audio
    moins le décalage de reprise ; position = maintenant − ancre), et `AirStoppedAtUtc`, instant d'un arrêt propre. L'ancre est posée au
    départ (même écriture que le statut `Playing` et `StartedAtUtc`), recalée à la fin d'une pause et à l'arrêt propre ; tout passe par le
    journal différé existant (une transition = une ligne réécrite, jamais d'écriture périodique). Avec l'identifiant de la ligne et son
    cue-in, c'est tout ce qu'il faut pour reprendre. Un serveur plus ancien ignore ces colonnes ; une ligne écrite par lui (sans ancre)
    reprend au temps écoulé depuis `StartedAtUtc`, dès le premier déploiement de cette version.
  - **Chargement** : la ligne `Playing` le **reste** (préchargée → en attente, inchangé) ; rien n'est réécrit avant la prise d'antenne, donc
    un second arrêt la retrouve telle quelle.
  - **Première prise d'antenne du processus** (`StationPlayoutService.TakeAir` → `AutomationEngine.ResumeAfterRestart`) : la ligne
    « à l'antenne » sans player la plus récente (pendant un enchaînement, celle qui entrait) reprend à cue-in + (maintenant − ancre), avec
    un fondu de 300 ms (`AutomationOptions.RestartResumeFade`), si : aucune heure fixe n'est tombée pendant l'arrêt ; il reste au moins
    3 s (`RestartResumeMinimum`) avant son segue **et** avant la prochaine heure fixe ; son fichier est là. Journal et incident
    « Reprise après redémarrage : « Titre » à 2:13 (arrêt de 6 s) », note de la ligne « reprise après redémarrage à 2:13 (arrêt de 6 s) ».
    Sinon (et pour toute autre ligne restée `Playing`) : ligne terminée « interrompu (redémarrage)[ : raison] » (« fin trop proche, reste
    0:01 », « heure fixe 19:45 passée pendant l'arrêt », « heure fixe 19:45 imminente », « fichier introuvable : … »), incident « Redémarrage :
    « Titre » non repris (…) », puis la reprise à l'heure courante habituelle : la suite part à son début, une heure fixe due fait foi (règle
    des restes du complément ADR-0011 du 2026-09-27), une heure fixe à venir n'est jamais lancée en avance. Seule la ligne à l'antenne est
    reprise : les lignes déjà passées restent sautées. Un départ jamais confirmé par le thread audio (rien n'était sorti) redevient en attente.
  - **Durée de l'arrêt** : arrêt propre → `AirStoppedAtUtc` ; arrêt brutal → dernier renouvellement du bail du verrou encore à notre nom
    (fin du bail − 10 s, renouvelé toutes les 3,3 s à l'antenne depuis l'ADR-0054) ; sinon « durée d'arrêt inconnue ». Au passage, le serveur relancé reprend le
    jeton de son propre bail au lieu d'échouer au renouvellement (« Renouvellement du bail serveur refuse ») jusqu'à son expiration.
  - **As-run honnête, une ligne par diffusion** : la ligne reprise garde son `StartedAtUtc` d'origine, donc sa clé (`serveur:ligne:départ`),
    et n'est écrite qu'à sa fin, durée jouée **sans** le trou de l'arrêt, note « repris après redémarrage (arrêt de 6 s) » (« coupe ; … » si
    elle est coupée). Rien n'est écrit pour elle à l'arrêt. Une ligne non reprise est écrite à la reprise (nouvel `EntryEventKind.Interrupted`,
    fin = instant de l'arrêt, durée jouée jusque-là, note « interrompu (redémarrage) ») : avant, elle disparaissait du relevé ; sauf si un
    studio tenait le verrou au démarrage (le processus précédent était en veille chaude : le studio a écrit son propre as-run). `Interrupted`
    ne déclenche pas les liaisons « fin d'élément » (ce serait un rejeu tardif, ADR-0012). Les relevés (`docs/reporting.md`) comptent des
    lignes d'as-run : un titre coupé par un redémarrage puis repris compte une fois.
  - **Arrêt propre** : SIGINT (`KillSignal` de l'unité) et désormais SIGTERM (`PosixSignalRegistration` : `kill`, Docker, arrêt système)
    passent par le même chemin ; `StationPlayoutService.PrepareShutdown()` arrête le moteur **avant** la fermeture des encodeurs : la ligne à
    l'antenne n'est pas marquée jouée, sa position exacte et l'instant de l'arrêt sont notés (`AutomationEngine.Stop`) ; une ligne en fin de
    vie (fondu demandé, segue passé) est terminée avec son as-run et ne reviendra pas ; une voix posée qui parlait est coupée (as-run de la
    voix). `TimeoutStopSec=20` gardé : étapes bornées (génération en cours 5 s, moteur 2 s, journal 2 s) et position écrite dans la seconde.
  - **Rendu d'antenne par un studio** (vérifié en test) : la veille chaude du serveur suit la playlist en temps réel, mais sa reprise lançait
    la ligne suivante **par-dessus** ce qu'elle jouait (deux titres en même temps). La reprise du serveur après un studio (rendu ou perdu)
    passe `continueOnAir` : ce que la veille joue continue tel quel (note « reprise : déjà à l'antenne »), rien ne part par-dessus. La commande
    `Resume`, les actions et la reprise de secours gardent le comportement d'avant. Dans l'autre sens (un studio prend l'antenne), le studio
    lance toujours la ligne suivante : le titre du serveur n'est pas dans son cache et le serveur le passe en fondu (limite connue).
  - **Titre des flux** : la première prise d'antenne peut partir avant l'abonnement des encodeurs ; `run` publie le titre en cours dès que
    les encodeurs sont prêts (avant : pas de titre jusqu'à l'élément suivant).
- **Limites connues** : une pause (ASSIST / LIVE) suivie d'un arrêt brutal reprend comme si la ligne avait continué (l'arrêt propre en pause,
  lui, note la position figée) ; un flux relayé reprend en direct (pas de recherche dans un flux) ; des « extraits à venir » montés dans
  `/tmp` (`PrivateTmp`, vidé au redémarrage) ne reprennent pas (fichier introuvable : la suite part) ; une voix posée déjà dite n'est pas
  rejouée ; le fondu d'entrée de 300 ms s'ajoute au trou du redémarrage (quelques secondes).
- **Écarté** : un fichier d'état local écrit à chaque transition (deuxième vérité à réconcilier avec la playlist en base, qui reste la
  référence et suit le même ordre d'écriture) ; une écriture périodique de la position (inutile : position = maintenant − ancre entre deux
  transitions) ; reprendre « là où le son s'est arrêté » en décalant toute la suite (la grille et les heures fixes restent à l'heure, seul le
  trou est perdu) ; reprendre aussi quand un studio prend l'antenne (pas de fichier en cache, fondu du serveur en même temps).
- **Tests** : `RestartResumeTests` (moteur réel, horloge décalée : redémarrage en cours de titre repris à la bonne position, fin trop proche
  → suivant et interruption notée, heure fixe tombée pendant l'arrêt → elle fait foi, heure fixe imminente → pas de reprise et top à
  l'heure exacte, double redémarrage à quelques secondes → même ligne, arrêt brutal → reprise depuis la dernière transition, ligne sans
  ancre d'un ancien serveur, une seule fin d'as-run et durée sans le trou, ligne en fondu à l'arrêt jamais revenue, départ non confirmé remis
  en attente, rendu d'antenne sans titre par-dessus) ; `RestartResumeServerTests` (service, journal différé, verrou et SQLite réels : arrêt
  propre puis reprise, une seule ligne d'as-run « repris après redémarrage (arrêt de 3 s) », ligne non reprise écrite « interrompu »,
  ligne laissée par une veille chaude fermée sans as-run serveur) ;
  `PlaylistStoreTests` (la ligne à l'antenne reste à l'antenne au rechargement, ancre et arrêt relus en UTC).

## Complément du 2026-11-08 — avec le flux de secours, la suite reprend là où elle en est — renvoi

Détail dans le **complément de l'ADR-0051 du 2026-11-08**. Ce qui change ici : quand le flux de secours couvre la station (et pouvait
prendre le relais) et que la ligne interrompue ne reprend pas, « la suite part à son début » ne vaut plus : la suite est projetée depuis le
segue de la ligne interrompue, ce qui est passé pendant l'arrêt n'est pas rejoué (note « passé pendant l'arrêt (flux de secours) », pas
d'as-run) et la ligne en cours reprend à sa position. Sans secours, rien ne change.

## Complément du 2026-11-15 — gardes de l'édition en direct de la playlist d'antenne (tranche A)

- **Constat** : les opérateurs retirent et déplacent des lignes de la playlist d'antenne en direct (`Remove`, `Move`, `MakeNext`,
  `SkipNext`). Rien n'empêchait de retirer le suivant déjà armé quelques millisecondes avant l'enchaînement : le thread audio peut l'avoir
  lancé alors qu'il n'est plus dans la playlist. Rien n'empêchait non plus de déplacer une heure fixe ni de couper un écran pub en deux, et
  l'audit d'un retrait ne gardait que le JSON de la commande (impossible de dire quel spot, de quelle campagne, était parti).
- **Règle partagée** `Radio.Automation.PlaylistEditRules` (partagé par le serveur et le poste, qui ne dépend que de
  `Playlist`, `PlaylistEntry` et du contrat) :
  1. une ligne **engagée** par le moteur (`AutomationEngine.IsCommitted` : son player est parti, ou il est armé derrière un player en fondu,
     dont l'enchaînement est manqué ou tombe dans moins de 300 ms), ou dont le **départ estimé** tombe dans moins de 20 s
     (`ImminentGuard`, la garde de « Régénérer la suite »), ne se retire pas, ne se saute pas (`SkipNext`) et ne se déplace pas, et rien
     ne passe devant elle. Au-delà de 20 s, retirer le suivant reste permis (Q12) : l'automation réarme le suivant à chaque tour ;
  2. une ligne à heure fixe ne se déplace pas (`Move`, `MakeNext`) quand le moteur tire les heures fixes, une ligne à heure souple quand
     il enchaîne tout seul : son heure décide de sa place (Q11). En LIVE, ou en ASSIST sans tir des heures fixes, « Jouer ensuite » un
     top puis PLAY NEXT reste permis, comme avant (relecture 2). Le retrait reste permis ;
  3. un déplacement qui tomberait au milieu d'un écran (lignes consécutives du même `Screen`) est **ramené au bord** : avant l'écran en
     remontant, après en descendant, après aussi quand l'écran est déjà commencé. Un spot se réordonne librement dans son propre écran ;
  4. rien ne se glisse juste devant une heure fixe qui part dans moins de 45 s (la garde `HardGuard` de « Régénérer la suite »).

  Un geste qui ne bouge rien (« jouer ensuite » sur le suivant, déplacement vers sa propre place) n'est jamais refusé.
- **Estimation du départ** (`AutomationEngine.EditContext`) : enchaînement depuis la fin de la ligne à l'antenne, **en AUTO seulement et
  hors pause** ; rien à l'antenne en AUTO une fois l'antenne lancée, le suivant part au tour suivant (départ « maintenant », protégé). Une
  heure fixe ne compte que si le moteur la tirera vraiment (AUTO, ou ASSIST avec `HardTimesFireInAssist`, une fois l'antenne lancée) et si
  elle n'est pas dépassée au-delà de sa tolérance (sa durée, au moins 1 s : le moteur la saute alors) ; sinon elle ne protège rien et ne
  fait pas barrière (relecture 1 : un flash de 14:00 encore en attente à 14:10 en LIVE bloquait toute la playlist). Une ligne « Commande »
  ne prend jamais l'antenne : elle n'a pas de départ à protéger, ne décale pas l'estimation de la suite et ne fait pas barrière.
- **Phrases** (`accepted: false`, même code HTTP 200 que les autres refus de ces commandes) : « « X » est déjà en train de partir à
  l'antenne : il ne peut plus être retiré. » (ou « sauté », « déplacé »), « « X » part dans moins de 20 secondes : il ne peut plus être
  retiré. », « « X » … : plus rien ne peut passer avant lui. », « « X » est calé à heure fixe : c'est son heure qui décide de sa place, il
  ne se déplace pas. », « L'heure fixe « X » part dans moins de 45 secondes : plus rien ne peut se glisser juste avant elle. ». Un recalage
  est accepté avec le message « ramené au bord de l'écran « … » : un écran ne se coupe pas » (`Move`) ou « placé après l'écran « … » … »
  (`MakeNext`).
- **Serveur** : `AirCommands.ApplyAsync` passe `Remove`, `Move` et `MakeNext` par `PlaylistEditRules.Apply`, qui **juge et applique sous le
  verrou de la playlist** : aucune autre modification (chargement d'heure, bouche-trou, autre poste) ne s'intercale entre le jugement et
  l'index appliqué. `SkipNext` juge le suivant avec la même garde que le retrait, puis demande le saut au moteur. `PlayNow`, `Insert`,
  `Recycle` et l'automation interne (heures fixes, bouche-trou, chargement des heures) ne passent pas par la règle : une horloge, un LOG ou
  une playlist sans geste d'opérateur jouent exactement comme avant.
- **Courses qui restent** (le moteur n'écrit pas sous le verrou de la playlist au moment du départ, et le saut passe par la file du
  moteur) : `StartSlot` marque la ligne « à l'antenne » hors verrou, au tour de boucle ; le jugement lit l'état des slots sans verrou. Une
  ligne jugée « pas engagée » peut donc partir dans la milliseconde qui suit, avant d'être retirée. En AUTO avec quelque chose à
  l'antenne, la marge de 20 s rend ce cas impossible (le suivant est protégé bien avant son départ). En AUTO **sans rien à l'antenne**, le
  suivant part au tour suivant : il est désormais protégé dès que l'antenne est lancée ; reste la ligne ajoutée dans la même milliseconde
  que ce tour (fenêtre d'un tour de boucle, une ligne qui part alors qu'elle vient d'être retirée de la liste). Corriger tout à fait
  demanderait que le moteur prenne le verrou de la playlist à chaque départ : écarté, le départ est sur le chemin temps réel. `SkipNext`
  est jugé sur la playlist puis exécuté plus tard par la boucle du moteur (file de commandes, au tour suivant) : entre les deux, le
  suivant peut changer (heure chargée, autre poste) et c'est alors la nouvelle première ligne en attente qui est sautée, sans avoir été
  jugée. Fenêtre d'un tour de boucle ; juger au moment de l'exécution demanderait de mettre la règle dans le moteur, écarté pour cette
  tranche.
- **Pause en ASSIST puis passage en AUTO** : l'antenne reste en pause (REPRENDRE est verrouillé en AUTO, complément du 2026-10-01), rien
  n'enchaîne tout seul : l'estimation ne compte pas d'enchaînement et le suivant n'est pas protégé par le délai de 20 s (il ne part pas).
  Une ligne armée derrière un player figé à moins de 300 ms de son enchaînement reste « engagée ».
- **Studio qui tient l'antenne** : la commande de la télécommande s'applique à la playlist du serveur. Le moteur du serveur est alors en
  **veille chaude** (`StationPlayoutService.GoStandby` : la ligne en cours part en fondu, l'automation continue de suivre la playlist dans
  son mode, rien n'est diffusé) ; les gardes sont jugées sur ce moteur, qui suit la même playlist à peu près au même instant que le studio
  mais n'est pas ce qui passe à l'antenne. L'antenne du studio est protégée par la même règle dans son moteur local (tranche B,
  `LocalAirController`).
- **Audit** : `air.Remove`, `air.Move` et `air.Insert` sont toujours tracés, `air.MakeNext` quand il est refusé ou recalé, `air.SkipNext`
  quand il est refusé, avec un texte lisible qui nomme la ligne et garde son identifiant : « Retrait de « Titre » de Artiste (spot) · écran
  « Écran pub H15 » · campagne « Campagne » · ligne n° 42 » (la campagne est lue dans la note « PUB · … » posée par le générateur),
  « Déplacement de … , avant « Suivant » » (ou « vers la position N », comptée à partir de 1, pour un refus), « Insertion de … » (seulement
  les lignes ajoutées à la main pour cet élément, pas celles que le moteur ajoute au même moment), suivi de « — refusé : motif » ou du
  message de recalage.
- **Poste** (tranche B) : la même règle dans `LocalAirController` quand le studio tient l'antenne, le geste grisé avec sa raison.
- **Tests** : `PlaylistEditRulesTests` (règle pure : 20 s, ligne engagée, ASSIST, pause, heure fixe et souple, heure fixe dépassée en LIVE
  et heures fixes tirées, commande à heure fixe, saut, écran dans les deux sens et écran commencé, heure fixe imminente, `Apply` sous le
  verrou ; vrai moteur en simulation : retrait du suivant armé demandé à 25 s, 20,5 s, 19,5 s, 200 ms et 20 ms de l'enchaînement, accepté
  puis appliqué ou refusé, sans silence ni titre retiré à l'antenne ; AUTO sans rien à l'antenne ; LIVE et AUTO pas lancée avec un flash
  dépassé), `ApiServerTests` : `Live_edits_of_the_air_playlist_are_guarded_and_audited_by_name` (refus, recalage, retraits, insertion,
  audit nommé d'un spot) et `Live_edits_are_refused_on_a_line_that_leaves_within_20_s_or_is_committed_on_the_real_automation` (vraie
  automation du serveur : refus « 20 s » et « engagé » de `Remove`, `SkipNext` et `MakeNext`, retrait lointain accepté, audit).

## Complément du 2026-11-15 (suite) — l'insertion passe par les gardes du direct

- **Constat** (sonde sur le vrai moteur, relecture de la tranche B) : la commande `Insert` échappait aux gardes. A à l'antenne, B engagé :
  insérer X au premier rang à venir faisait jouer X avant B. Insérer après une ligne d'écran coupait l'écran : la musique tombait entre
  deux spots.
- **Règle** (`PlaylistEditRules.EvaluateInsert`, même fichier partagé) : l'index demandé (compté dans la liste entière, jamais avant la
  première ligne en attente) est **recalé vers la fin**, jamais refusé, jusqu'à ce que plus rien ne bouge :
  1. s'il reste à cet index ou après une ligne engagée ou qui part dans moins de 20 s (mêmes conditions que le reste), la ligne passe
     **juste après la dernière** d'entre elles : « placé après « B », qui est déjà en train de partir à l'antenne » ou « …, qui part dans
     moins de 20 secondes » ;
  2. un index **au milieu d'un écran** (ligne précédente et ligne suivante du même écran, l'écran commencé ou non) passe **après
     l'écran** : « placé après l'écran « … » : un écran ne se coupe pas ». L'index du début d'un écran (devant son premier spot, pas encore
     parti) ne bouge pas ;
  3. un index juste devant une heure fixe **que le moteur tirera** et qui part dans moins de 45 s passe après elle : « placé après l'heure
     fixe « … », qui part dans moins de 45 secondes ». Une ligne « Commande » ne compte pas.

  Le recalage est sûr : il ne fait qu'avancer l'index, rien de ce qui était dans la playlist ne bouge, et la ligne insérée part après ce qui
  est déjà engagé. Le message d'acceptation dit le dernier recalage (null sinon).
- **Atomicité** : `PlaylistEditRules.ApplyInsert` choisit l'index et insère sous le verrou de la playlist par la nouvelle méthode partagée
  `Playlist.InsertAt(entry, place)`.
- **Serveur** : la commande `Insert` (`AirCommands`, `ServerActionHost.InsertByOperatorAsync`) passe par la règle, à l'index donné
  (élément de la médiathèque) comme aux positions `Top`, `Next` et `End`. Les insertions des listes d'actions programmées, des heures
  (`InsertHour`, `InsertHourNext`), du bouche-trou et du secours n'y passent pas : elles jouent comme avant.
- **Recycler** (relecture de `d22a36b`) : remettre en suivant la copie d'un élément déjà joué est une insertion d'opérateur au premier
  rang à venir. La commande `Recycle` passe donc par la même règle et le même recalage (`Playlist.RecycledCopyOf`, nouvelle méthode
  partagée, puis `PlaylistEditRules.ApplyInsert`) : jamais devant le suivant engagé, jamais entre deux spots d'un écran commencé.
  `Playlist.Recycle` reste, sans garde, pour les autres appelants.
- **Contexte lu au bon moment** : `ServerActionHost.InsertByOperatorAsync` reçoit `engine.EditContext` (une fonction) et le lit une seule
  fois, après la lecture de l'élément en base et juste avant l'insertion sous verrou : l'état de l'antenne jugé n'a pas la durée de la
  requête de retard.
- **Choix assumés, hors gardes** : `PlayNow` (« ON » : la ligne passe en suivant et part tout de suite, verrouillé en AUTO) et « Charger une
  heure » (`LoadHour`, `Playlist.InsertHourNext` : l'heure part en suivant, devant ce qui reste à venir) mettent **volontairement** des
  lignes devant le suivant. Ce sont des gestes de transport ou de programmation explicites, qui remplacent la suite au lieu de s'y glisser :
  les recaler les viderait de leur sens. Le suivant déjà armé est alors libéré ou coupé par le moteur comme avant (`ReclaimFor`, fondu de
  PLAY NEXT). Les insertions des heures (`InsertHour`), du bouche-trou, du secours et des listes d'actions ne passent pas non plus par la
  règle. `ServerActionHost.InsertMediaAtAsync` (interface partagée `IActionHost`) n'a plus d'appelant de la télécommande : il reste, sans
  garde, documenté comme tel.
- **Audit** : `air.Insert` garde son texte, suivi du message de recalage (« Insertion de « … » …, avant « … » — placé après l'écran « … » :
  un écran ne se coupe pas »).
- **Tests** : `PlaylistEditRulesTests` (insertion devant une ligne engagée ou à moins de 20 s → juste après elle, insertion lointaine
  inchangée, milieu d'écran → après l'écran, début d'écran inchangé, écran commencé, heure fixe tirée imminente → après elle ; vrai moteur :
  insertion au premier rang demandée à 200 ms de l'enchaînement → après B, B part à 30 s puis X, sans silence ; à 5 s → devant B) ;
  `ApiServerTests` (`An_insertion_never_splits_a_screen_and_the_audit_says_where_it_went`, et sur la vraie automation du serveur :
  insertion devant le suivant qui part → juste après lui). Les deux tests d'API échouent sans le correctif.
- **Tests (relecture de `d22a36b`)** : `PlaylistEditRulesTests.A_recycled_copy_goes_through_the_insertion_guards` (copie recalée après
  le suivant engagé, après un écran commencé), `ApiServerTests.Recycling_never_drops_the_copy_between_two_spots_of_a_started_screen`
  (échoue sans le correctif), `ServerActionHostTests.An_operator_insertion_reads_the_air_state_after_the_database_and_just_before_inserting`.

## Complément du 2026-11-16 — voix posées par l'opérateur, audit du recyclage, listes d'actions

- **Voice track posé dans la playlist d'antenne** (`POST S/voicetracks` avec `playlistEntryIdBefore` ou `playlistEntryIdAfter`) : il
  contournait les gardes (`AirCommands.InsertAfter` / `InsertBefore`) et pouvait passer devant le suivant engagé, ou devant une ligne qui
  part dans moins de 20 s. Une voix est **liée à sa voisine** (elle annonce B, ou suit A en révisant ses marqueurs) : la recaler la
  détacherait de ce qu'elle annonce. Elle est donc **refusée**, pas recalée, partout où une insertion serait recalée : devant une ligne
  engagée ou qui part dans moins de 20 s, au milieu d'un écran, juste devant une heure fixe tirée à moins de 45 s, après une ligne déjà
  passée. Nouvelle méthode partagée `PlaylistEditRules.BoundInsertRefusal` (le poste la recopie). Le serveur pré-juge avant d'enregistrer
  le WAV (409 « voice track non posé », rien n'est écrit), puis rejuge sous le verrou de la playlist à la pose : si l'antenne a avancé
  pendant l'envoi, 409 aussi, la voix reste en médiathèque et rien n'est inséré (ni les marqueurs du précédent révisés). Les deux refus
  sont audités `vt.register` en échec, avec la raison. Une voix visant une ligne inconnue, ou « avant » une ligne déjà partie, se comporte
  comme avant (ajoutée en fin, ou seulement enregistrée).
- **Audit du recyclage** : `air.Recycle` est audité comme les autres gestes d'édition (« Recyclage de « … » … · ligne n° N, copie ligne
  n° M, avant « … » — placé après … »), refus compris.
- **Choix assumé, hors gardes** : les **listes d'actions déclenchées à la main** (bouton du poste, raccourci, entrée GPIO) insèrent leurs
  lignes sans passer par la règle, comme les listes d'actions programmées. Ce sont des automatismes préparés à l'avance par la radio, dont
  l'effet doit être celui qui a été configuré (un jingle à cet endroit, un flux en suivant) : un recalage silencieux en changerait le sens.
  Qui prépare une liste d'actions choisit où elle insère.
- **Tests** : `PlaylistEditRulesTests.A_voice_track_is_refused_where_an_insertion_would_be_moved` ;
  `ApiServerTests.A_voice_track_is_refused_in_the_middle_of_a_screen_and_posed_in_front_of_it`, la voix devant le suivant qui part sur
  la vraie automation du serveur (`Live_edits_are_refused_…`) et l'audit du recyclage (`Recycling_never_drops_…`) : tous trois échouent
  sans le correctif.

## Complément du 2026-11-06 : changer d'antenne dans le même processus — côté poste

Le poste change de station et de mode depuis sa barre de titre, sans repasser par la connexion. Fermer une session en studio local rend d'abord l'antenne au serveur (`ClientSession.ReleaseAirAsync`) : le serveur reprend à l'heure courante sans attendre la fin du bail. La nouvelle session se prépare avant que l'ancienne ne se ferme, et changer de station ouvre toujours en télécommande. Une antenne n'est donc jamais prise, ni perdue, sans geste confirmé.

## Complément du 2026-11-15 : édition en direct de la playlist depuis l'Antenne (poste)

Les animateurs veulent retoucher la playlist pendant l'antenne sans changer de page. **Pas de mode édition à bascule** : les gestes restent toujours
disponibles et sont protégés par les gardes de la règle partagée, le verrou de transport en AUTO et la confirmation des gestes destructifs.

- **Ajouter un élément…** (Inser, menu de la ligne, un seul bouton « + » discret dans la barre de la playlist) : une recherche dans la
  médiathèque par-dessus l'antenne (`PlaylistAddPickerViewModel`, calquée sur le choix d'un son du cartoucheur ; le serveur cherche, une
  page arrive). L'élément va **juste après la ligne choisie** à l'ouverture, en fin de playlist sans ligne choisie, par l'insertion
  existante (`InsertAtAsync`, commande `Insert` avec `Index`). Sous la recherche, Espace, Suppr, Inser et Ctrl+↑ ↓ n'agissent pas sur la
  playlist ; FADE, STOP, carts et modes passent. Une recherche tapée pas encore revenue n'insère rien.
- **Ctrl+E depuis l'Antenne édite les repères de la ligne**, plus ceux de l'élément en médiathèque : `PlaylistLineCueStore` lit l'onde et
  les marqueurs automatiques de l'élément, montre ce que la ligne joue, enregistre par la commande `SetCues`. La fiche (`PUT
  /api/media/{id}/cues`) n'est écrite que si « Enregistrer aussi dans la médiathèque » est coché (décoché à chaque ouverture) ; un refus
  de la ligne n'écrit rien dans la médiathèque. L'éditeur de mix est mis en avant dans le menu de la ligne (« Enchaînement avec la
  suivante »). 
- **Gardes** : la règle `PlaylistEditRules` (fichier partagé) juge chaque geste. Le poste
  l'applique deux fois : dans `MainViewModel` pour griser le geste et dire pourquoi (infobulle du bouton et du menu, bandeau quand la
  touche est pressée, étiquette « Dépôt refusé : … » sur la ligne visée pendant un glisser, puis bandeau au lâcher), et dans
  `LocalAirController` quand le studio local tient l'antenne (refus du moteur du poste, `AutomationEngine.IsCommitted` compris). Relié au
  serveur, c'est le serveur qui décide ; le poste ne fait qu'annoncer, avec une estimation du départ (backtiming affiché), le refus que
  le serveur rendrait. Le studio local juge et applique sous le verrou de la playlist (`PlaylistEditRules.Apply`, comme le serveur depuis
  la relecture 1). Le pré-jugement du poste donne à la règle la vraie nature de chaque ligne (une Commande ne fait ni départ ni barrière)
  et l'heure de départ déjà avancée de l'ancre. `HardTimesFire` : vrai en AUTO une fois l'antenne lancée, faux en LIVE ; en ASSIST, le
  réglage du moteur qui tient l'antenne (studio local, démonstration) ; relié au serveur, le contrat ne le porte pas : le poste ne pré-juge
  alors rien et affiche la raison du serveur (`MainViewModel.AssistHardTimesProbe`). « Jouer ensuite » et le déplacement d'une heure fixe
  ne sont refusés que si elle est tirée, d'une heure souple qu'en AUTO lancée ; le saut du suivant refusé par le serveur s'affiche avec sa
  raison comme toute commande refusée.
- **Relecture 1 (2026-11-15)** : l'insertion suit la garde d'insertion de la règle (`EvaluateInsert` pour le pré-jugement de « Ajouter un
  élément… », `ApplyInsert` sous le verrou dans `LocalAirController`, même règle que le serveur) : jamais refusée,
  recalée après la ligne qui part, après un écran, après une heure fixe tirée imminente ; l'avis de recalage (celui du serveur ou du
  moteur, à défaut celui du poste) s'écrit dans le bandeau (`IAirController.LastNotice`). Le poste ne se croit « lancé » que si une ligne
  est à l'antenne ; **PRÊT** n'est affiché que quand le poste connaît ses decks (`HoldsAirProbe`) ; les gardes se calculent en une passe
  (une seule playlist jugée, seules les lignes proches jugées : 1 ms pour 420 lignes, contre 41 ms).
- **Puce d'état d'antenne** sur la ligne à venir, en capitales et toujours écrite : **PART** (engagée, ou départ estimé dans moins de
  20 s : ni retrait ni déplacement), **PRÊT** (chargée sur un deck), **SUIVANT** (la prochaine, pas encore chargée).
- **Écarté** : un mode édition à bascule (une étape de plus à chaud, et un mode oublié ouvert) ; une barre d'outils d'édition en plus
  (la page reste lisible : un seul « + ») ; un raccourci pour « Recharger » (tranche D).
