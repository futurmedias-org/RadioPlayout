# ADR-0011 — Programmation musicale : horloges, grille, rotation, log par heure

[English](0011-programmation-musicale.md) · **Français**

**Statut** : accepté (2026-09-21)

**Décisions** :
- **Modèle** : une *horloge* est une suite ordonnée de créneaux (`Pick` = un élément d'une source, `Item` = élément fixe,
  `Template` = les créneaux d'un modèle musical, `Marker` = heure fixe / souple à un décalage, `Fill` = remplissage jusqu'au
  prochain repère). Une *source* = catégorie (avec sous-catégories) et/ou dossier virtuel (avec sous-arbre) + filtres année,
  énergie, genre, humeur. La *grille* affecte une horloge par jour de semaine × heure locale ; les *exceptions de date*
  (journée entière ou heure précise) sont prioritaires. Les heures sont parcourues en UTC : le jour du changement d'heure
  compte 23 ou 25 heures sans cas particulier.
- **Rotation** : parmi les candidats qui passent les filtres durs (dayparts, dates, durée maximale), on garde ceux qui respectent
  les séparations titre / artiste / album, le flux d'énergie (jamais deux lents de suite, l'habillage intercalé ne compte pas)
  et le plafond par catégorie, puis on tire au hasard parmi les N % **les moins récemment diffusés**. Si rien ne passe, les
  règles sont assouplies par paliers fixes (énergie → album → artiste ½ → titre ½ + artiste ¼ → tout), et **chaque palier
  utilisé est un conflit écrit** dans le rapport et sur la ligne. L'historique inclut l'as-run, le log déjà planifié (avant
  *et* après l'heure générée) et la playlist en attente.
- **Remplissage** : jusqu'au prochain repère à la tolérance près ; si aucun élément ne tient, on prend celui qui dépasse le
  moins plutôt que de laisser un trou (un repère souple se décale, une heure fixe coupe : jamais de silence).
- **Log par heure** en base (`LogHours` / `LogEntries`, copie figée des champs comme la playlist) avec rapport de conflits
  JSON par heure. Le chargeur (`LogLoader`) pousse les heures dans la playlist 2 h à l'avance en marquant la base **avant**
  d'écrire en playlist (pas de doublon si la base tombe). Une heure chargée est verrouillée : elle s'édite dans la playlist.
- **Éditeur** : remplacer (nouveau tirage dans la source du créneau, règles vérifiées contre le reste du log), retirer, insérer,
  déplacer, regénérer une heure ; l'heure fixe reste attachée à la position, pas à l'élément déplacé. Chaque édition recalcule
  les heures projetées et les conflits de durée.

**Alternatives écartées** : génération directe dans la playlist (impossible à relire ni à regénérer heure par heure) ;
règles « dures » sans assouplissement (heure vide dès qu'une petite catégorie est épuisée) ; assouplissement silencieux
(l'antenne tourne mais personne ne sait que les séparations ne sont plus tenues) ; sélection purement aléatoire (rotation
inégale) ou purement LRU (prévisible).

**Mesure** : 20 300 titres, 24 h générées et persistées en 1,2 s sur SQLite (objectif < 10 s).

## Complément du 2026-09-23 — conflits lisibles (retour : « on comprend rien aux erreurs / alertes »)

- **Constat** : les conflits étaient écrits pour le développeur. « RuleRelaxed #29 TWINSBFIT - Strong and Ready : toutes les règles
  ignorées : piste à 60 min (fenêtre 180 min, pénalité 20), titre à 60 min (fenêtre 180 min, pénalité 20), artiste à 60 min (fenêtre 120 min,
  pénalité 35) (1 éligible(s)) », « Trou de 2:07 avant l'heure souple 21:46:40 UTC (silence à l'antenne) » : jargon (nature brute, palier,
  fenêtre, pénalité), heures en UTC dans un studio à Paris, et jamais un mot sur ce qu'il faut faire. Le compteur « 0 erreur(s), 1
  avertissement(s) » n'aidait pas davantage.
- **Décision : trois morceaux par conflit, partout.** (1) un **libellé** court qui nomme le problème, tiré d'un **catalogue unique**
  (`ScheduleConflictText` dans Radio.Contracts, par nature × gravité : « Rotation assouplie » / « Règles ignorées » / « Écart accepté »
  pour `RuleRelaxed` selon la gravité, « Heure trop courte » / « Écran incomplet », « Heure déjà à l'antenne » / « Heure conservée »…) ;
  (2) une **phrase** écrite par le serveur : ce qui s'est passé, en **heure locale de la station** (jamais d'UTC : `HourTiming.Apply`
  reçoit le fuseau, `LogGenerator.Local`), durées en m:ss, titres nommés, source nommée (`MediaCatalog.Describe` : « la catégorie MUSIQUE »,
  jamais « cat 42 ») ; (3) un **conseil** (`Advice`) : quoi faire et dans quel onglet, spécialisé quand le serveur en sait plus (nom de la
  source, nature du repère, écran), sinon celui du catalogue. Les chiffres (fenêtres, pénalités, palier, éligibles, écarts, tolérance)
  survivent dans `Detail`, montré en infobulle avec la nature brute pour le support. Gravités en mots d'opérateur : **À CORRIGER**
  (l'antenne aura un problème), **À VÉRIFIER** (ça passera, moins bien que demandé), **INFO** (pour mémoire) ; `IsError` / `IsWarning`
  inchangés.
- **Contrat** : `ScheduleConflictDto(Kind, Severity, HourStartUtc, Position, Message, Advice = null, Detail = null)` — additif, un ancien
  client ignore les deux champs, un ancien serveur ne les écrit pas et le client prend le conseil du catalogue. Deux natures ajoutées
  (numériques sur le fil, donc sans casse) : `ManualEdit` pour les notes d'audit « Heure modifiée à la main » / « Voice track inséré à
  la main » (qui passaient pour des « écarts acceptés ») et `ScreenFull` pour l'écran pub plein (qui passait pour une « heure trop longue »).
  `PickOutcome` porte la nature de l'échec (`FailureKind`) au lieu d'un préfixe de chaîne, et deux textes : `Violations` en mots
  (« même artiste il y a 34 min (minimum 1 h) », « même titre 20 min plus tard (minimum 3 h) » grâce à `SeparationIndex.NearestOffset`
  signé, « deux titres lents de suite », « plafond de 2 par heure déjà atteint ») et `Detail` en chiffres ; les paliers se disent en mots
  (« séparations réduites : titre de moitié, artiste au quart », plus de ½ / ¼). La note de la ligne prend la forme courte lisible.
- **Client** : une seule vue `ConflictRow` pour la fenêtre Programmation et le rapport du dialogue Générer (pastille, libellé + « #n »,
  phrase, « → conseil », infobulle) ; le rapport est **regroupé par libellé** (« Rotation assouplie ×14 », à corriger d'abord, groupes longs
  repliés, « Tout déplier ») au lieu de 150 lignes plates ; résumé « 24 heures générées, 933 éléments · 2 problèmes à corriger · 5 points à
  vérifier · 1,2 s » ; liste des heures « 1 à corriger · 1 à vérifier » (rien quand l'heure est propre) ; bouton **« ? »** → `ConflictHelpWindow`,
  le vocabulaire complet pour apprendre les libellés. CLI : libellé + phrase + conseil par conflit, groupés par heure.
- **Écarté** : traduire côté client seulement (le serveur connaît la source, le repère, la campagne : la phrase doit venir de lui) ;
  garder les chiffres dans la phrase « pour les experts » (c'est exactement ce qui rendait le texte illisible : ils vivent dans le détail) ;
  une table de messages par langue (une seule langue de studio, le catalogue est déjà le point unique) ; masquer les INFO (un conflit
  n'est jamais caché : ADR d'origine).
- **Tests** : catalogue couvrant chaque nature (smoke), textes du générateur (heure locale, aucun « UTC », conseil et détail toujours
  présents, phrases des repères et des heures), `Explain` en mots et en chiffres, groupes et résumé du dialogue Générer, ligne / aide /
  groupe rendus hors écran avec les thèmes.

## Complément du 2026-09-27 — heures fixes et insertion de l'heure (retour : « les tops horaires configurés à heure fixe doivent démarrer la playlist à 00:00 »)

- **Constat** (serveur d'essai, 25/09, heures de 17:00, 18:00 et 19:00 UTC avec un top *Hard* en position 0, chargées à H:55 derrière les restes
  de l'heure en cours) : ce n'était pas la programmation, c'était l'automation autour de l'heure fixe.
  1. **Top jamais joué** (20:54:37 « Durban », 367 s, déborde ; 21:00:12 « heure fixe 19:00:00 depassee ») : l'heure fixe n'était jamais
     préchargée. À l'heure, `FireHard` la trouvait hors player, la remontait en tête, cherchait un slot libre (A à l'antenne, B et C
     préchargés : aucun) et recommençait à chaque tick jusqu'à ce que le retard dépasse la durée du top (12 s) : sautée.
  2. **Heure suivante jouée avant son top** (19:58:52 → 19:59:24, huit jingles des positions 2+ ; « Better Days », fin de l'heure, jamais
     joué) : l'*auto float* du backtiming (ADR-0008) comblait le trou avant l'heure fixe avec les éléments courts qui la suivaient et
     déplaçait après elle l'élément qui aurait débordé ; `FireHard` replaçait en plus après le top tout ce qui restait devant lui, ce qui
     décalait toute l'heure suivante (« Angèle » à 20:00:05 au lieu de la position 1).
  3. **Top lancé 7 s trop tôt** (19:59:46 SILENCE, 19:59:53 « Reprise d'antenne sur TopHoraireReseaux ») : le palier de la sécurité
     d'antenne (`AirSafetyMonitor` → `ServerAirSafetyActions.Resume` → `ResumeAtCurrentTime`) prenait l'heure fixe comme « élément
     théoriquement à l'antenne » (heure projetée future, donc position 0) et la démarrait tout de suite.
  4. **Tops souples** (7 horloges sur 8 importées de mAirList avec `StartOfHour Timing="Soft"`) : ils attendent la fin du titre en cours
     (09:01:55) ; et PLAY NEXT, une erreur de fichier ou la reprise pouvaient lancer une heure souple avant son heure.
  5. « à venir 0 » en fin d'heure et ~17 s de silence avant la reprise de secours : conséquence des points 1 à 3.
- **Décisions**
  - **A. Le top part à l'heure exacte.** La prochaine heure fixe en attente est préchargée dans un player au plus tard 30 s avant
    (`AutomationOptions.HardPreloadLead`). Sans player libre, le player préchargé (pas encore parti) dont l'élément est le plus loin dans la
    liste est libéré pour elle : son élément redevient « en attente », rien n'est perdu ; jamais un player qui tient une heure fixe, ni un
    player armé dont le segue tombe dans les 300 ms (il est peut-être déjà en train de partir). À l'heure : fondu de ce qui joue (`HardFade`)
    et départ. La boucle du moteur se réveille à l'instant exact (sommeil puis attente active de moins de 40 ms, une fois par heure fixe) ;
    `StartedAtUtc` est l'horodatage du thread audio ramené sur l'horloge du moteur. Mesuré en test : départ à ±20 ms de HH:00:00 (période
    audio de 10 ms). « Pas de player » ne mène plus à « heure fixe dépassée » : à l'heure, un player est pris (libéré, ou un fondu coupé sec
    au tick suivant si les trois jouent). Pendant un enchaînement, l'élément « à l'antenne » est celui qui entre, pas celui qui s'éteint.
  - **B. Rien après un top en attente ne joue avant lui.** La première heure fixe en attente de la liste est une barrière : seul ce qui la
    précède (et elle) est préchargé ; ni l'enchaînement, ni la reprise après trou, ni la reprise à l'heure courante (donc la reprise de
    secours du serveur), ni PLAY NEXT en AUTO ne démarrent une heure fixe ou souple avant son heure. PLAY NEXT en AUTO devant un top pas
    encore dû coupe l'élément en cours et laisse le bouche-trou combler ; en ASSIST / LIVE, PLAY NEXT reste libre et prime (inchangé).
    **Fin de l'auto float** : `Backtiming` ne réordonne plus rien, l'ordre de la playlist fait foi ; il annonce ce qui ne démarrera pas
    avant l'heure fixe (conflit `Overflow` : « il sera sauté à l'heure » ou « inséré à la main, il passera juste après ») et la coupure du
    dernier élément parti avant elle (`Truncation`), en heure locale de la station (`BacktimingOptions.TimeZone`).
  - **C. Trou avant l'heure fixe : un bouche-trou, pas un silence.** Dès qu'un trou d'au moins 3 s (`GapFillMinimum`) est prévu et commence
    dans moins de 30 s, le moteur demande un élément à `AutomationEngine.GapFiller`, l'insère juste avant l'heure fixe (origine
    « bouche-trou », note « bouche-trou avant l'heure fixe 21:00 », incident « Trou de 0:42 avant l'heure fixe 21:00 : bouche-trou « … » »)
    et l'enchaîne comme un élément normal ; l'heure fixe le coupe en fondu. Côté serveur, la source est **celle du remplissage de secours** :
    `ServerAirSafetyActions.PickGapFillerAsync` → `ServerActionHost.PickGapFillerAsync`, même réserve que `InsertFromSource` et que
    l'anti-silence (`SourcePoolAsync` : `--emergency-category`, sinon toute la médiathèque, les moins récemment diffusés, hors lignes en
    attente) ; le plus court qui couvre le trou, sinon le plus long (le moteur en redemande, huit au plus par heure fixe) — **source
    remplacée le 2026-09-29** (comblages courts, musique de l'heure, musique seulement : voir le complément plus bas). Un bouche-trou qui
    n'a pas servi est retiré à l'heure. Trou de moins de 3 s : silence court accepté. AUTO seulement ; en studio local, pas de source : le
    trou reste un silence, mais le top ne part jamais en avance.
  - **D. Restes de l'heure précédente : sautés.** À l'heure fixe (et à la reprise quand elle est déjà due), les lignes encore en attente
    devant elle sont sautées (statut sauté, note « sauté : heure fixe 21:00 » en heure locale, événement de saut, un incident récapitulatif)
    au lieu d'être replacées après elle. Exceptions, qui passent juste après l'heure fixe dans leur ordre : les **insertions à la main**
    (nouveau marqueur `PlaylistEntry.Origin` = `Manual`, posé par la commande `Insert` et le glisser-déposer d'un poste, le dépôt d'un voice
    track, le recyclage, les insertions en studio local) et les lignes à heure imposée plus tardive. Les lignes « Commande » restent (elles
    s'exécutent au départ de l'heure fixe). Le marqueur (`Origin` : autre, log, à la main, bouche-trou) et l'heure de log d'origine
    (`LogHourUtc`) sont persistés (`PlaylistEntries`, migration `PlaylistOrigin`) et échangés (contrat 1.4, champs facultatifs `origin`,
    `logHourUtc`) : un studio qui prend l'antenne garde les insertions à la main.
  - **E. L'heure chargée est insérée à sa place.** `Playlist.InsertHour` (utilisée par `LogLoader`, donc aussi par « Charger l'heure
    suivante ») : avant la première ligne en attente prévue plus tard (heure de log postérieure, ou heure imposée hors log à partir de la fin
    de l'heure), sinon en fin de liste, jamais devant ce qui joue ou a joué ; les lignes sans heure déjà en attente (insertions, secours)
    restent devant ; un événement à heure imposée inséré en avance dans l'heure est rangé parmi ses lignes à son heure (sinon la règle D
    sauterait la demi-heure qui le précède). Idempotent : état en base, heure déjà présente en playlist (même `LogHourUtc`), et un seul
    chargement à la fois (bouton et chargement périodique passent par la même porte). Horizon par défaut porté à **15 min**
    (`--horizon`, `LogLoader.DefaultHorizon`) : l'heure suivante arrive vers H:45 (au lieu de H:55, ADR-0020), bien avant le préchargement.
  - **F. Soft de début d'heure = Hard dans la playlist.** Au chargement (`SchedulingMapping.ToPlaylistEntry(ligne, heure)`), un élément
    *Soft* dont l'heure imposée est le début de l'heure de log devient *Hard* : le top part à 00:00. Horloges et log en base inchangés
    (journal « repère souple du début d'heure joué comme heure fixe »). Les *Soft* en cours d'heure gardent leur sens (après le titre en
    cours) mais ne démarrent jamais avant leur heure.
- **Écarté** : lancer le top en avance pour combler le trou (déjà écarté par l'ADR-0008 : un top à 59:40 est pire qu'un trou) ; garder
  l'auto float « dans l'heure » (c'est lui qui avançait les jingles de l'heure suivante ; un bouche-trou est explicite, marqué, coupé à
  l'heure) ; replacer les restes après le top (décale toute l'heure suivante, qui reste en retard jusqu'au top d'après) ; un player réservé
  au top (ne règle pas les studios à deux players et masque le problème) ; convertir les *Soft* dans les horloges importées (l'exploitant parle
  de l'antenne, pas des horloges ; la conversion au chargement se défait en une ligne).
- **Tests** : les trois pannes du serveur d'essai rejouées sur le moteur réel (horloge décalée, backend audio nul) et vérifiées **en échec sur le
  code d'avant** (« heure fixe 21:00:00 depassee » ; « Sweeper 1 » à 20:59:58 avant le top ; top à 20:59:57,85 sur reprise de secours), puis
  vertes ; départ à ±20 ms, libération du player préchargé, top inséré au dernier moment avec les deux players occupés, restes sautés avec
  note et insertions à la main gardées, bouche-trou coupé à l'heure (une seule demande, même pendant l'enchaînement), trou court sans
  bouche-trou, PLAY NEXT en AUTO / ASSIST, Soft en cours d'heure jamais en avance, trois heures de suite (trop longue, trop courte, trop
  longue) avec trois tops à HH:00:00 ±20 ms et aucune ligne d'une heure avant son top ; insertion à sa place, idempotence, course bouton /
  minuterie, horizon de 15 min, Soft de début d'heure converti, persistance du marqueur, source du bouche-trou. Tests d'heures fixes dans une
  collection sans parallélisme (mesures à 20 ms).

## Complément du 2026-09-29 — source des bouche-trous (retour : « des beds seuls et une émission d'une heure pour boucher un trou »)

- **Constat** (journal du serveur d'essai, 27 au 29/09) : le bouche-trou et la reprise de secours tiraient dans la même réserve,
  `--emergency-category` si elle est passée, **sinon toute la médiathèque**, « les moins récemment diffusés » d'abord. Rien n'étant configuré
  sur le serveur d'essai, les éléments jamais diffusés passaient devant : 8 bouche-trous sur 12 étaient des « Bed » instrumentaux à −15 dB
  (« Bed - CUT 005 CAGE (reggaeton) -15db », catégorie « 2 HABILLAGE POUR VT ») diffusés seuls ; un trou de 39:40 avant 19:00 a été
  « comblé » par « LA VOYANCE EM01P2 », émission parlée de 58 min (nature *Other*) ; la reprise de secours a lancé « LA VOYANCE EM03P1 »
  (1 h) à 18:33.
- **Décisions**
  - **Sources configurables par station, à chaud** (réglages serveur `ServerSettings`, lus à chaque demande, comme
    `logger.retentionDays:RADIO`) : `filler.shortCategories:<STATION>` (codes séparés par des virgules ; trous et restes de trou de moins de
    60 s), `filler.longCategories:<STATION>` (défaut : **la musique de l'heure en cours**) et `emergencyCategory:<STATION>` (secours ;
    `--emergency-category` de `run` reste prioritaire). Réglage en ligne de commande : `radio-server station set <STATION>
    [--filler-short CODES|default] [--filler-long CODES|default] [--emergency-category CODE|default]`, relecture `station show`, résumé
    au démarrage de `run`. Défaut des courts : **aucun** — il n'existe pas de nature « comblage » : `Category.Kind = 4` est *Ad* (Pub),
    les comblages de mAirList sont rangés sous la racine PUB (dossier n° 4) ; ils se configurent explicitement.
  - **Musique de l'heure** : catégories des lignes *Music* du log principal de l'heure du trou (et des lignes de la playlist venues de
    cette heure) ; à défaut de log, catégories des créneaux de son horloge (source propre, séquence du créneau ou de la case de grille).
    Seules les catégories de nature *Music* comptent (l'habillage d'une horloge n'en est pas).
  - **Règles de choix** (bouche-trou comme secours) : uniquement des éléments *Music* — sauf dans une catégorie courte configurée, où tout
    élément jouable (hors flux et commandes) est accepté — ; jamais Bed, Jingle, Id, Other, Voicetrack, Pub, Flux, Commande ; **7 min au
    plus** (jamais une émission) ; jamais la corbeille, les doublons ni les fichiers manquants (hors catalogue) ; jamais une catégorie
    dont le nom ou le code commence par « > » ou par « Z » suivi d'un séparateur ou d'un second Z (« Z_HORS_DIFFUSION_COMBLAGE »,
    « Z ARCHIVES » ; « Zouk » reste diffusable), sous-catégories comprises, **sauf si elle est configurée explicitement** ; jamais une
    ligne déjà en attente dans la playlist.
  - **Rotation** : le tirage est celui de la programmation (`RotationSelector` : séparations piste / titre / artiste / album, pénalités,
    paliers d'assouplissement) sur l'historique de la génération (as-run, log planifié, playlist en attente : `SchedulingService.LoadRotationAsync`),
    complété par la playlist en mémoire ; chaque titre retenu est inscrit dans l'historique, la suite respecte ses propres séparations.
    Le dernier palier (toutes les règles ignorées) n'est accepté que sur la dernière source (« toute la musique »), plutôt qu'un silence.
  - **Au plus juste, plusieurs titres** (`GapFillPlanner`) : à chaque pas, dans l'ordre des sources, le plus court qui couvre le reste
    du trou (tirage « au plus près » de la durée restante parmi les moins pénalisés, la fenêtre aléatoire de la station) ; à défaut un titre
    de la source, et on recommence jusqu'au top : le dernier seul est coupé en fondu par l'heure fixe. Ordre des sources : un reste de moins
    de 60 s passe d'abord par les courts ; puis les longs (réglage ou musique de l'heure), la catégorie de secours, toute la musique.
  - **Moteur** : `AutomationEngine.GapFiller` reçoit `GapFillRequest(Gap, GapStartUtc, HardTimeUtc)` et rend `GapFill(Entries, Source)` ;
    la suite est insérée dans l'ordre juste avant l'heure fixe (note « bouche-trou avant l'heure fixe 19:00 »). Si elle ne couvre pas tout
    le trou (source épuisée), le moteur **redemande** quand le reste approche (30 s avant, huit demandes au plus par heure fixe). Journal et
    incident : « Bouche-trou (musique de l'heure : 2 Superhit / 3 Hit, 12 titres) avant l'heure fixe 19:00 : trou de 39:40 (« … », « … », …) ».
- **Écarté** : garder « toute la médiathèque » comme défaut en excluant seulement les beds (les émissions, les voicetracks et les catégories
  hors diffusion restaient possibles) ; une nature « comblage » déduite du nom de catégorie (fragile : « COMBLAGE » est aussi dans
  Z_HORS_DIFFUSION_COMBLAGE) ; un seul long élément coupé au top pour un grand trou (une émission de 58 min pour 39 min) ; tirer au hasard
  sans les séparations (le même titre pouvait revenir dans l'heure) ; exclure tout nom commençant par « Z » (écartait « Zouk »).
- **Tests** : les trois cas du serveur d'essai rejoués sur une médiathèque qui les reproduit (bed jamais diffusé écarté, émission longue écartée,
  trou de 39:40 comblé par douze titres de la musique de l'heure dont seul le dernier passe le top), trou court → comblage configuré au plus
  juste (35 s pour 20 s) puis deux comblages enchaînés pour 50 s, musique de l'heure tirée du log puis de l'horloge, rotation respectée
  (titres de l'as-run écartés, la source suivante complète), réglages pris à chaud (y compris une catégorie « Z_ » configurée), lignes en
  attente jamais reprises, nommage « > » / « Z_ » ; moteur réel : suite de trois titres enchaînée dans l'ordre et seul le dernier coupé à
  l'heure, suite partielle complétée par une nouvelle demande pendant le premier titre.

## Complément du 2026-09-29 — durée d'antenne effective (retour : « les heures se terminent avant le top, le bouche-trou s'entend »)

- **Constat** (serveur d'essai, ~46 h d'antenne jusqu'au 29/09) : 13 trous, de 9 s à 2:13 (« Trou de 0:13 avant l'heure fixe 17:00 », « Trou de
  2:13 avant l'heure fixe 18:00 »…), comblés par le bouche-trou (décision C du 27/09), audible depuis la fin de l'auto float. Dans les
  heures en base, la somme des `AirLengthMs` des lignes vaut `PlannedMs` (08:00 +30 s, 09:00 +24 s, 10:00 +22 s, 11:00 −10 s,
  13:00 −27 s) : le générateur croyait ses heures pleines.
- **Mesure** : rejeu déterministe de l'antenne (`AirSimulation`, tests) — le vrai moteur, les vrais players et le vrai bus, sur horloge
  manuelle calée sur l'audio rendu, sans carte son (`AudioEngineOptions.ManualEventPump`, `AutomationEngine.StartStepped` / `Step`,
  internes) ; une heure se rejoue en ~1 s. Heures générées par le vrai générateur sur une station réaliste (marqueurs variés : segue et
  fondu, sans segue, sans cue-out, cue-in décalé, segue collé au cue-out ; jingles avec segue en fin, « sur intro », sans segue ; tops ;
  titres électro de 6 à 10 min), passées par le chemin de l'antenne (ligne de log, ligne de playlist, `InsertHour`).
  1. **Le moteur n'enchaîne pas plus tôt que le plan.** Chaque ligne part au départ de la précédente plus son temps d'antenne (segue,
     sinon cue-out ; le fondu de sortie commence au segue et ne décale rien) à un pas près (20 ms), sans cumul, quel que soit le profil de
     marqueurs. Fin réelle = fin planifiée à 0,5 s près.
  2. **L'écart est dans le plan.** Le remplissage s'arrêtait dès qu'il était à moins de la tolérance de la station (30 s) de sa cible, et
     quand le dernier titre ne tenait pas, prenait « le plus proche », quitte à déborder de plusieurs minutes. Mesuré avant correction :
     six heures d'affilée +1:36,6, **−0:12,1** (trou de 12 s, l'ordre de grandeur du serveur d'essai), +1:30,8, +0:24,6, +1:22,9, +1:12,1 ;
     heures seules « journée » +1:16,9, « électro » +4:22,4, « habillage » +2:00,2, « musique » +0:08,3. Une heure courte laisse un trou
     avant le top ; une heure longue saute ses restes au top (décision D).
  3. **Deux retards du moteur** (jamais d'avance) : un segue passé sans suivant prêt (trois players pris par des fins en fondu après des
     éléments courts à la suite) faisait attendre le suivant jusqu'à la fin de la ligne (+0,5 s à +7 s mesurés) ; un repère souple dû
     entre le segue et le cue-out partait à la fin de la ligne (+5 s mesurés) au lieu de son heure.
  4. **Le poste projetait autrement** : « durée − 3 s » (point de mix par défaut) pour chaque ligne, repères souples ignorés : son écart au
     point fixe ne correspondait ni au générateur ni au moteur.
  5. Un trou de 2:13 ne s'explique pas par la durée : le moteur joue le plan. Il faut qu'il manque des lignes à l'heure (fichier manquant
     ou illisible sauté, extraits à venir non montés, ligne interrompue par un redémarrage ou une reprise : le reste du titre est perdu) ;
     à vérifier dans les incidents du 28/09 vers 17:57.
- **Décisions**
  - **A. Une seule vérité : `AirTime` (Radio.Automation).** `NextStartMs` (segue, sinon cue-out, sinon fin du fichier, borné ; jamais de
    point de mix par défaut), `LineMs` (du cue-in au départ du suivant, 0 pour une « Commande »), `NextStartAt` (départ du suivant :
    enchaîné, à son heure fixe — ancre comprise —, ou au plus tôt à son heure souple), `Effective` (départ du suivant − départ de la ligne).
    Utilisée par `PlaylistEntry.NextStartMs` / `AirLength` (donc le point de départ posé dans le player, le reste affiché, le bouche-trou),
    `Backtiming`, `MixTransition`, `Candidate.AirLength` (générateur), `PlannedEntry.From(ligne)` (le temps d'antenne est recalculé depuis
    les marqueurs, jamais repris de la colonne `AirLengthMs`), `HourTiming.Apply`, le départ des lignes dans `LogGenerator`, et le poste.
  - **B. Le générateur vise 60:00 à −5 s / +10 s** (`LogGenerator.FillEarlyMs` / `FillLateMs`), en temps d'antenne effectif, de
    préférence un peu long : un léger débordement est coupé en fondu par le top, un trou appelle un bouche-trou. « −5 s » devient la
    tolérance de la station si elle est plus serrée (écran pub à 2 s). Même mesure pour toutes les cibles de remplissage (« jusqu'à »,
    prochain repère, fin de l'heure), moins ce que les créneaux qui suivent le remplissage occuperont avant le repère (éléments fixes :
    leur temps d'antenne ; extraits : durée nominale ; tirages : médiane de leur source). Loin de la fin, tirage normal ; dès que le reste
    n'est plus couvert quel que soit le titre tiré (couverture estimée par les 1er et 9e déciles des temps d'antenne des sources suivantes
    du cycle), chaque tirage se choisit, **règles de rotation respectées d'abord** (`PickRequest.AirLengthOk`, `MaxRelaxLevel` 0) :
    1) un élément qui finit 0 à 10 s après la cible, sinon juste avant, de la source du tour puis des autres sources du bloc (un jingle
    à la place du dernier titre) ; 2) un titre qui laisse un reste finissable par les sources suivantes ; 3) si le moindre titre du tour
    déborderait de beaucoup, un élément plus court d'une autre source ; 4) la même chose en assouplissant les règles (toujours écrit),
    puis le titre dont la fin tombe au plus près de +5 s. À 10 s ou moins de la cible sans rien qui finisse dans la fenêtre : arrêt
    (le bouche-trou couvre au plus 10 s). Mesuré sur 4 horloges × 3 graines × 96 heures (station réaliste) : **toutes les heures dans
    la fenêtre** (−5,0 à +10,0 s, moyenne +4 s), aucune règle assouplie sur les 72 heures × 4 horloges du test ; même avec des jingles
    impossibles à séparer (120 min pour 40 jingles tirés 27 fois par heure), toutes dans la fenêtre (règles de jingles assouplies,
    écrites). Génération de 24 h sur 20 300 titres : 9,8 s avant, 9,9 s après.
  - **C. Le moteur suit la règle quand le suivant n'est pas prêt au segue.** Le segue atteint sans suivant armé (événement
    `SegueReached` sans player démarré, en AUTO, hors fondu demandé) marque la ligne ; le suivant part dès qu'il est dû et chargé
    (reprise après trou élargie), sans attendre la fin de la ligne : un repère souple part à son heure, un élément bloqué par des
    players occupés part dès qu'un player se libère. Une heure fixe reste une barrière (décision B du 27/09).
  - **D. Le poste (client 0.2.10) projette comme le moteur** : temps d'antenne de chaque ligne par `AirTime`, heure souple attendue,
    heure fixe à son heure (ancre comprise) ; onglet HORLOGES (durée d'un élément fixe, moyenne d'une catégorie) et éditeur de cue au
    même temps d'antenne. En démonstration sans serveur, la simulation garde son point de mix à 3 s de la fin.
  - **E. Heures déjà générées : pas de régénération automatique.** Le changement vaut pour les heures générées après le déploiement ;
    les heures en base gardent leurs lignes (±30 s comme avant, trous comblés par le bouche-trou). Pour les heures futures, sur le
    serveur d'essai, après déploiement du serveur :
    `radio-server program generate RADIO 2026-09-30 48 --keep-manual` (48 heures à partir du 30/09 à 00:00 heure de Paris ; sans `--keep`,
    qui garderait toutes les heures existantes ; `--keep-manual` garde les heures éditées à la main). Pour le reste de la journée en
    cours : `radio-server program generate RADIO 2026-09-29 24 --keep-manual`. Effet sur les heures déjà chargées dans la playlist :
    **aucun** — elles sont verrouillées (avertissement « déjà chargée dans la playlist d'antenne : elle n'a pas été regénérée ») et
    finissent comme prévu ; les heures passées non chargées sont regénérées sans effet (jamais chargées). Les écrans pub (`--list`) se
    regénèrent de la même façon si besoin.
- **Écarté** : rétablir l'auto float (il masquait l'erreur du plan en jouant l'heure suivante en avance) ; un point de mix par défaut de
  3 s côté moteur (sans segue, rien ne doit chevaucher) ; serrer seulement la tolérance à 5 s (le « plus proche » débordait encore de
  plusieurs minutes) ; un quatrième player (change les decks du poste, ne corrige pas le plan) ; régénérer d'office les heures en base
  (jamais de programmation changée dans le dos de l'opérateur).
- **Reste connu** : un élément bloqué par trois players occupés part dès qu'un player se libère (fin du premier fondu), pas au segue
  exact ; les extraits à venir comptent leur durée nominale (8 s par titre) jusqu'au montage ; un fichier plus court que son cue-out
  finit avant son segue (donnée de médiathèque, pas de durée).
- **Tests** : `AirTimeSimulationTests` — une heure générée puis rejouée par le moteur réel pour quatre horloges (musique seule, musique et
  jingles, électro aux titres longs, habillage enchaîné) : fin réelle = plan à 1 s près et dans la fenêtre du top, chaque ligne à moins
  d'1 s de son heure ; **six heures d'affilée** avec chargement à H−15 : aucun trou de plus de 10 s avant un top, aucun top retardé
  (+20 ms, un pas), fin réelle = plan ; segue manqué (le suivant part à 17,3 s au lieu de 24,3 s) ; repère souple pendant l'outro (65 s au
  lieu de 70 s). **Vérifiés en échec sur le code d'avant** (écarts ci-dessus), verts après. `AirTimeTests` (règle), générateur (fenêtre
  sur 72 heures × 4 horloges sans règle assouplie, segue plutôt que cue-out, réserve pour le jingle de fin, même règle que le
  backtiming), sélecteur (filtre de temps d'antenne et plafond d'assouplissement), poste (projection au segue, repère souple attendu,
  écart au point fixe ; durée d'un élément dans l'éditeur d'horloges).

## Complément du 2026-09-30 — heure complète, écrans compris (retour : « des playlists qui se stoppent à 52, il faut vraiment avoir 1 h au total de diffusion »)

- **Constat** (serveur d'essai, 22 au 30/09) : trois causes cumulées, aucune dans la durée des titres.
  1. **Écrans jamais générés** : les listes séparées `PUB15` (« Ecran pub H15 », cible 95 s) et `PUB45` (80 s) n'avaient d'heures que
     pour le 22 et le 23/09. La fenêtre Programmation et `program generate` ne généraient que la liste principale (jusqu'au 30/11) :
     depuis le 24/09, à chaque :15 et :45, « InsertList : liste « PUB15 » inconnue ou sans heure planifiée » et aucun écran à l'antenne.
  2. **Heures principales pleines sans les écrans** : planifiées à 60:00 (17:00 → 60:10, 18:00 → 60:01) sans réserver leur place ; avec
     les écrans insérés, l'heure aurait fait ~63 min et le top aurait coupé le dernier titre ; toute réservation sans écran inséré laissait
     un trou (« Trou de 2:46 avant l'heure fixe 18:00 », comblé par le bouche-trou).
  3. **Rien ne générait tout seul** : un trou de 5 jours (26 → 30/09) a laissé l'antenne sans log.
  Et à l'écran, la dernière ligne de l'heure pouvait partir à H:52 (« Freeze », Kygo, 7:55, départ 01:52:00) sans qu'aucune colonne dise
  qu'elle finissait à 01:59:54 : d'où « l'heure s'arrête à 52 ».
- **Décisions**
  - **A. « Générer une période » = toutes les listes** : service (`GenerationOptions.AllLists`), API (`GenerationRequestDto.AllLists` ;
    absent, la liste principale vaut toutes les listes : un poste 0.2.10 en profite), CLI `program generate` sauf `--list X`, poste
    « GÉNÉRER LA JOURNÉE » sur la liste principale et « Toutes les listes (écrans puis principale) » dans Générer…. Ordre : les écrans
    d'abord (ordre des listes), puis la liste principale, qui lit leurs heures fraîchement générées. `--keep` / `--keep-manual` valent pour
    toutes. Rapport : totaux et détail par liste (`GenerationReportDto.Lists`), conflits d'un écran préfixés de son nom. `--list MAIN` : la
    principale seule. Un écran généré seul (`--list PUB15`, écran affiché dans la fenêtre, édition d'une heure d'écran) **recalcule la
    durée des heures principales** planifiées de la période (`RetimeMainHoursAsync` : heures projetées, durée, écart, conflits de durée ;
    ni les lignes ni la version ne changent).
  - **B. La principale réserve la place des écrans ; l'événement fait foi** (`ScreenPlanner`, `ScreenBreak`). Une liste est insérée à
    l'heure H si l'un de ses événements actifs (action `InsertList`, directe ou dans une liste appelée par `RunList`) a une heure nominale
    dans H : c'est l'heure que l'action lit. Durée réservée : la durée planifiée (`AirTime`) de l'heure de l'écran si elle existe (vide =
    rien d'inséré, 0), sinon la cible `TargetMs` de la liste si sa grille a une horloge à H (écran pas encore généré). Instant : le tir de
    l'événement (avance comprise) ; à heure fixe (`timing=Hard`), l'heure nominale plus le décalage. Une liste sans aucun événement n'est
    jamais réservée ; si elle a une heure planifiée non vide, la principale le dit (nouvelle nature `ScreenNotInserted`, « Écran non
    inséré », À VÉRIFIER). Un écran inséré par une ligne « Commande » de l'horloge n'est pas réservé (limite connue).
  - **C. Chaque écran à sa place, comme à l'antenne.** `InsertList` en position Next insère l'écran **après la ligne qui suit** celle qui
    joue au tir (la suivante est déjà préchargée) ; en position Top, juste après celle qui joue ; à heure fixe, à son heure (ce qui joue est
    coupé). La projection (`HourTiming.Apply(…, screens)`) et le générateur appliquent cette règle ligne à ligne : la fin d'heure réserve
    tous les écrans (60:00 − 1:35 − 1:20 ≈ 57:05 de principale), un repère ou un « jusqu'à » seulement ceux qui passeront avant lui (un
    écran tiré pendant la dernière ligne avant un repère passe après le repère : le compter ferait attendre le repère en silence). La
    fenêtre −5 s / +10 s s'applique au **total** ; `PlannedMs` et `DeltaMs` comptent les écrans, `LogHourRow.ScreensMs` (migration
    `HourScreens`, contrat `LogHourDto.ScreensMs`) garde la part réservée ; conflits « L'heure planifiée, écrans compris, dépasse 60:00 ».
  - **D. Moteur : une insertion devant des éléments préchargés prend un player.** Mesuré sur le rejeu : l'écran inséré à :15 attendait
    la fin d'un fondu (le troisième player tenait la ligne d'après, déjà préchargée) et partait 3,4 s en retard, et toute l'heure avec lui :
    +11,1 s au top au lieu des +7,6 s planifiés. Le player préchargé dont l'élément passe le plus tard est désormais libéré pour celui qui
    passe avant lui (jamais une heure fixe, ni un player armé à moins de 300 ms de son segue ; `AutomationEngine.ReclaimFor`). Au passage,
    `InsertList` relie les lignes de l'écran aux vrais identifiants de playlist (il enregistrait ceux des copies d'avant insertion : 0).
  - **E. Écran vide ou absent à l'insertion** : rien n'est inséré (heure vide, liste sans heure) ; la place réservée devient un trou avant
    le top suivant, **comblé par le bouche-trou existant** (décision C du 27/09, sources du 29/09) et écrit au poste (« trou de 1:35
    comblé par le bouche-trou »). Une durée réelle différente de la réservation (écran régénéré après la principale) est rattrapée par le
    recalcul de la décision A ; une heure déjà chargée ne bouge plus.
  - **F. Génération automatique** (`AutoGenerationService`, dans `radio-server run`, tâche de fond hors de la boucle d'antenne) : chaque
    nuit à 03:30 heure de la station, toutes les listes, de l'heure suivante à la fin de J+N (N = 14), **sans toucher aux heures
    existantes** (`--keep`) ; rapport journalisé (résumé, problèmes « À CORRIGER » un par ligne) ; au démarrage, rattrapage immédiat si
    l'horizon planifié est sous N jours ; incident au poste (`RaiseIncident`, nature « programmation ») si l'horizon passe sous 7 jours (une
    fois par jour) ou si une génération échoue (nouvel essai toutes les 15 min, 8 au plus par jour). Horizon = fin de la liste principale
    **sans trou** à partir de l'heure suivante (un trou au milieu compte : c'était le cas du 26 au 30/09). Réglages serveur lus à chaque
    tour : `scheduling.autoGenerate.enabled|time|days|alertDays:<STATION>`, `radio-server station set RADIO --auto-generate on|off
    --auto-generate-at 03:30 --auto-generate-days 14 --auto-generate-alert 7` (« default » pour revenir au défaut), relecture
    `station show` ; `run --no-autogenerate` pour un lancement.
  - **G. Une seule génération à la fois** (`GenerationLock`) : une ligne `scheduling.generationLock:<id station>` des réglages serveur,
    créée à la prise (la clé primaire refuse la seconde), supprimée à la fin ; bail d'une heure (processus arrêté en pleine génération).
    Poste : 15 s d'attente puis 409 « génération en cours » ; CLI : 2 min ; génération automatique : aucune attente, nouvel essai plus tard.
  - **H. Poste (client 0.2.11)** : colonne **Fin** (départ + temps d'antenne) et ligne de synthèse « Fin de l'heure 01:59:54 · top
    02:00:00 » sous la dernière ligne de l'heure (avant chaque top, et sous la dernière ligne chargée quand elle finit à moins de 15 min du
    top de son heure de log), complétée du trou (« comblé par le bouche-trou » en AUTO sur le serveur, « avant le top » sinon) ou du
    débordement « coupé en fondu », en ambre hors de la fenêtre du top.
- **Écarté** : réserver une durée forfaitaire par heure (fausse dès qu'un écran est vide ou plus long) ; générer les écrans dans le log
  principal (ADR-0020 : cycle d'édition et reporting propres) ; retrancher à chaque repère les écrans tirés avant lui, sans regarder où ils
  passeront (première version : faux quand l'écran part pendant la dernière ligne avant un repère souple, l'heure attendait le repère) ;
  régénérer d'office les heures principales à l'arrivée des écrans (jamais de programmation changée dans le dos de l'opérateur : leur
  durée est recalculée, l'opérateur régénère) ; un cron système (la génération doit voir les mêmes réglages et le même verrou que le
  poste, et lever ses incidents au poste).
- **Mesures** : 4 horloges × 3 graines avec deux écrans (95 + 80 s) : principale entre 57:00 et 57:15, total dans la fenêtre ; sans écran,
  60:00 dans la fenêtre. Rejeu moteur de l'heure avec les écrans insérés à :15 et :45 comme `InsertList` (JOURNEE, MUSIQUE, HABILLAGE) :
  fin réelle = plan à 0,1 s près (+7,7 s, +0,5 s, +2,2 s), chaque ligne à 20 ms de son heure projetée écrans compris, top à +20 ms ; avant
  la décision D : +3,4 s de retard par écran, +11,1 s au top.
- **Tests** : `HourCompleteTests` (réservation 57:05 et total 60:00 ± fenêtre, heure sans écran, écran généré sans réservation, placement
  Next / Top / heure fixe dans la projection ; `ScreenPlanner` : heure d'écran puis cible, écran vide, écran sans événement, avance, heure
  fixe, `RunList`, événement désactivé ; moteur : écran inséré devant une ligne préchargée parti au segue ; rejeu de trois horloges),
  `HourCompleteServiceTests` (toutes les listes dans l'ordre et réservation, cible puis recalcul après un écran généré seul, écran non
  inséré, verrou pris puis rendu, bail expiré repris ; génération automatique sur horloge manuelle : rattrapage au démarrage, rien à 03:29 et
  passage à 03:30, heure retouchée conservée, incident d'horizon une fois par jour, verrou pris → incident puis nouvel essai, réglages à
  chaud), poste `HourEndTests` (colonne Fin et ligne de synthèse, trou / débordement / fenêtre, rendu hors écran dans les trois thèmes, PNG).
- **Mise en antenne** : section « Heures complètes et écrans dans l'heure » de `docs/guide/administration/mise-en-antenne.md` (écrans générés, heures principales futures
  régénérées avec `--keep-manual`).

## Complément 2026-09-30 : une heure commence toujours à son top

Constat sur le serveur d'essai : le repère « Start de l'heure » avait été retiré de l'horloge « FLUX - General sans info ». Les heures générées
ensuite avaient un top sans heure fixe (`Timing` normal) ; au redémarrage du serveur à 16:57, la reprise a lancé le top de 17:00 trois
minutes en avance. Règle ajoutée au chargement dans la playlist : **la première ligne d'une heure de la liste principale part à 00:00 en
heure fixe stricte** quand l'horloge ne lui donne aucun repère (comme le repère souple de début d'heure depuis le 27/09). Les horloges et
le log en base ne changent pas. Conséquence voulue : un élément qui déborde d'une heure sur la suivante (mix DJ d'une heure pile, par
exemple) est coupé en fondu par le top suivant.

## Complément du 2026-09-30 — écrans dans l'heure (retour : « quand je génère une journée, je n'ai pas les écrans pubs H15 et H45 »)

- **Constat** (serveur d'essai) : dans mAirList, le modèle « FLUX - General sans info » porte ses écrans comme des lignes de l'heure
  (`AllFromSubPlaylist SubPlaylist=1 Duration=110` après le bloc 1, `SubPlaylist=2 Duration=100` après le bloc 2), remplis par les modèles
  « PUB - H15 » / « PUB - H45 » : on les voit d'avance dans l'heure et dans la playlist. Chez nous (import ADR-0032), `AllFromSubPlaylist`
  n'était qu'une réservation de temps et l'écran n'apparaissait qu'à :15 / :45, inséré par son événement. L'exploitant a alors posé dans
  l'horloge principale deux créneaux **AdBreak** (liste principale, sans libellé, 15:00 et 45:00 en heure fixe) : un AdBreak de la liste
  principale ne tire que les spots réservés pour elle — aucun (toutes les campagnes sont terminées depuis le 21/03/2026) — donc rien.
  Relecture du générateur au passage : un créneau vide ne posait pas d'heure fixe, mais **un créneau à heure fixe qui produit plusieurs
  éléments donnait son heure à chacun** (trois spots d'un AdBreak à 15:00 : tous à 15:00, chacun coupait le précédent ; même chose pour un
  bloc de séquence ou un remplissage à heure fixe).
- **Décisions**
  - **A. Créneau « Écran (liste séparée) »** (`ClockSlotKind.ListInsert` = 7, `ClockSlot.LogListId`, migration `ScreenSlots`, contrat 1.5) :
    à la génération d'une heure principale, les lignes de l'heure de cette liste — générée juste avant (toutes les listes, écrans d'abord) —
    sont recopiées à cette place, dans l'ordre, chacune marquée de sa liste et du nom du groupe (`LogEntryRow.ScreenListId` / `ScreenName`,
    `SourceLabel` gardé). La première prend l'heure du créneau (Hard : l'écran part à l'heure, ce qui joue est coupé en fondu ; Soft : pas
    avant) ; sans heure, elle suit la ligne précédente (comme le conteneur mAirList après le bloc musical). Seulement dans une horloge de la
    liste principale, une fois par liste (refus explicite sinon ; refus aussi d'un créneau sans liste, ce qu'enverrait un poste 0.2.11).
  - **B. L'heure de l'écran est intégrée** (`LogHourRow.State` = 2) : l'événement `InsertList` de :15 / :45 ne l'insère pas une seconde fois
    — il compte les lignes de l'écran déjà dans l'heure principale (même heure) et rend ce nombre sans erreur ; un état 2 sans copie
    (incohérent) est inséré comme avant. `ScreenPlanner` ne réserve plus un écran intégré et ne le dit plus « non inséré ». Une heure
    principale régénérée sans le créneau (ou importée) rend l'écran à son événement (état 0).
  - **C. Les copies suivent leur écran** : un écran régénéré seul (`--list PUB15`, heures principales gardées par `--keep` / `--keep-manual`)
    ou édité met à jour sa copie dans l'heure principale planifiée (à la place de la première copie, même heure fixe), sans changer ses
    autres lignes ni sa version (`RetimeMainHoursAsync`) ; écran disparu, vide ou déjà passé : copies retirées sans reporter leur heure fixe
    sur une autre ligne (conflit « Écran non généré »). Une ligne d'écran ne se remplace, ne se retire ni ne se déplace dans l'heure
    principale (« modifiez-la dans la liste de l'écran ») ; une insertion au milieu d'un écran passe après lui. Supprimer une liste retire
    ses copies et ses créneaux.
  - **D. Temps de l'heure** : les lignes recopiées sont des lignes de l'heure (`AirTime`), la cible reste 60:00 à −5 s / +10 s au total.
    Un remplissage borné (« Bloc 1 jusqu'à 14:30 ») suivi immédiatement d'un créneau Écran à heure fixe plus tardive (15:00) **vise l'heure
    de l'écran** (sinon un trou restait devant lui) ; la réserve d'un remplissage compte un écran enchaîné qui le suit. Écran non généré à
    cette heure : avertissement (« Écran non généré »), heure vide : information (« Écran vide », nouvelle nature `ScreenMissing` = 14) ;
    l'écran garde alors sa réservation d'événement.
  - **E. Heure d'un créneau pour son premier élément seulement** : un AdBreak, un bloc de séquence, un remplissage ou un écran à heure fixe
    donne son heure à son premier élément, les suivants enchaînent. Un créneau vide (AdBreak sans réservation, écran absent) ne pose
    d'heure sur aucune ligne (jamais de repère orphelin qui couperait le titre en cours au milieu de l'heure) ; il reste une cible pour le
    remplissage qui le précède (les blocs gardent leur structure). Conseil de l'AdBreak vide de liste principale à heure fixe : utiliser un
    créneau « Écran (liste séparée) ».
  - **F. Antenne** : le chargeur amène les lignes des écrans avec l'heure (note = code de la liste comme `InsertList`, champ `Screen` =
    nom de l'écran sur la ligne de playlist, persisté) et charge l'heure de l'écran (état 1, chaque ligne reliée à sa ligne de playlist :
    l'as-run remonte à l'écran). `InsertList` pose aussi `Screen` : les écrans insérés par événement sont groupés de la même façon au poste.
  - **G. Poste (client 0.2.12)** : onglet LOG et playlist d'antenne, lignes d'un écran groupées sous une bande non jouable « ÉCRAN PUB H15 ·
    1:35 » (texte primaire, barre et filet de la couleur pub, filet pub sur chaque ligne du groupe) ; résumé d'heure « 2 écrans intégrés
    02:55 » ; REMPLACER / RETIRER / DÉPLACER grisés sur une ligne d'écran avec le rappel de l'endroit où la modifier ; état « INTÉGRÉ » d'une
    heure d'écran ; onglet HORLOGES : « + Écran (liste séparée) », liste choisie dans la rangée, estimation = durée cible de l'écran, le bloc
    d'avant visant l'heure fixe de l'écran comme au générateur.
  - **H. Serveur d'essai** : `radio-server clock screens RADIO [--from-mairlist --source …] [--dry-run]` (`ScreenSlotConverter`) convertit les AdBreak
    de liste principale sans campagne en créneaux Écran vers la liste de leur minute (dans la base de la station pilote 15 → PUB15, 45 → PUB45 ; correspondance réglable depuis le 2026-10-30, voir
    `docs/migration-mairlist.md` ; heure et timing gardés) et,
    avec la base mAirList d'origine, ajoute aux horloges importées sans créneau Écran un créneau enchaîné après le bloc qui précédait chaque
    `AllFromSubPlaylist` ; les autres créneaux et les horloges déjà dotées ne bougent pas ; rapport ligne à ligne. Procédure : `docs/migration-mairlist.md`.
- **Écarté** : générer les spots des écrans directement dans la liste principale (ADR-0020 : cycle d'édition, remplissage et reporting
  propres aux écrans ; les campagnes réservent un écran) ; garder la réservation seule et « afficher » l'écran au poste sans ligne (la
  playlist d'antenne ne l'aurait toujours pas à l'avance) ; désactiver d'office les événements d'écran (une horloge sans créneau, ou un écran
  généré après la principale, passent encore par eux, et ils ne doublent jamais) ; convertir tout AdBreak de liste principale sans regarder
  les campagnes (un AdBreak réservé est voulu) ; donner l'heure d'un créneau vide à l'élément suivant (c'est le repère orphelin).
- **Tests** : `ScreensInHourTests` (lignes recopiées à la bonne place, première à 15:00 pile, bloc d'avant visant 15:00, total dans la
  fenêtre pour trois graines ; écran enchaîné derrière le bloc ; écran non généré / vide ; écran déjà passé non recopié ; AdBreak vide à
  heure fixe sans repère orphelin ; spots d'un AdBreak réservé enchaînés ; `ScreenPlan` sans réservation ni « non inséré » pour un écran
  intégré ; copies rafraîchies sans heure orpheline ; **rejeu moteur** : écran à 15:00 et 45:00 à 20 ms près, top suivant à HH:00:00),
  `ScreensInHourServiceTests` (toutes les listes : copies, état 2, 60:00 ; liste sans créneau → événement et réservation ; écran régénéré ou
  édité seul → copie à jour ; horloge sans créneau → écran rendu à son événement ; lignes d'écran non éditables, insertion après le groupe,
  import ; chargeur : groupe, note, heure d'écran chargée et reliée ; validation des horloges ; suppression d'une liste ; `clock screens` sur
  les horloges du serveur d'essai et une base mAirList simulée, simulation, relance sans doublon, AdBreak gardés si des campagnes réservent la
  principale), `ServerActionHostTests` (InsertList ne double pas un écran intégré, état 2 sans copie inséré et groupé, moteur d'actions sans
  erreur), `MairListImporterTests` (`AllFromSubPlaylist` → créneau Écran), poste `ScreenGroupsTests` (en-têtes de l'onglet LOG, commandes et
  rappel, état INTÉGRÉ, playlist groupée et serveur 1.4 sans groupe, éditeur d'horloges : ajouter / modifier / enregistrer / retirer / refus,
  compteur de temps ; fumée trois thèmes et PNG `log-ecran-h15-1600x900.png`, `log-ecran-h45-1600x900.png`, `playlist-ecran-1600x900.png`).

## Complément 2026-10-01 : « Charger l'heure suivante » ne saute jamais des jours

Constat sur le serveur d'essai : le 26/09, pendant le trou de programmation du 26 au 30/09, le bouton « Charger l'heure suivante » a chargé la
première heure planifiée, celle du 01/10 à 00:00. Marquée chargée, elle a été ignorée par la régénération puis par le chargement
automatique le moment venu : 11 s de silence et une reprise de secours à minuit le 01/10. Le bouton ne charge plus que l'heure suivante ou
celle d'après (au plus deux heures devant l'heure en cours) et répond « aucune heure planifiée dans les deux prochaines heures » sinon.

## Complément 2026-11-04 : une heure vide est regénérée (retour : « si une heure est vide, ça doit remettre l'auto-génération »)

Constat sur une station créée avant l'import de sa base mAirList : la génération automatique de sa création a écrit 14 jours d'heures
principales **vides** (aucune horloge dans la grille à ce moment-là). Comme la génération de la nuit et le chargement « n'écrasent jamais une
heure existante », ces heures vides bloquaient la programmation pour de bon. À l'antenne, l'heure en cours était vide, et le bouton « Charger
l'heure suivante » prenait l'heure d'après celle que l'on attendait.

- **Génération sans écraser** (nuit, rattrapage, `--keep`) : une heure de la liste principale **sans aucune ligne**, ni chargée ni modifiée
  à la main, compte comme manquante. Elle est regénérée si la grille lui donne maintenant une horloge ou un modèle ; sinon elle n'est pas
  touchée (pas d'erreur « sans horloge » chaque nuit pour une heure laissée vide exprès). Le journal dit « dont N heure(s) vide(s)
  regénérée(s) ».
- **Chargement** (horizon H:45 et bouton) : une heure principale vide de la fenêtre à charger est regénérée d'après la grille juste avant
  d'entrer dans la playlist, toutes listes (écrans d'abord), avec un verrou d'attente de 5 s. Un essai par heure ; si une génération tourne
  déjà ailleurs, nouvel essai au passage suivant.
- **Non touchées** : heures modifiées à la main, heures déjà chargées, heures qui portent des voix. L'alerte d'horizon compte toujours une
  heure vide comme planifiée.

## Complément 2026-11-04 : vider la playlist et charger l'heure voulue (retour : « un bulk pour vider et charger l'heure qu'on veut, et l'heure actuelle au temps actuel »)

- **Vider** (`ClearPending`, programmateur) : tout ce qui reste à venir part, l'élément à l'antenne va au bout. Les heures **à venir**
  ainsi retirées (plus aucune de leurs lignes dans la playlist) repassent « à charger » : elles reviennent à leur heure (H:45) au lieu
  d'être perdues. L'heure en cours et les heures passées restent chargées : on les remet avec « Charger une heure ».
- **Charger une heure** (`LoadHour`, programmateur, contrat 1.16) : l'heure choisie de la liste principale, chargée ou non. Une heure vide
  est d'abord regénérée d'après la grille ; rien n'est retiré de la playlist tant que l'heure demandée n'est pas jouable.
  - **L'heure en cours remplace tout ce qui reste à venir** (retour : « quand on charge l'heure en cours, ça doit override ce qui est déjà
    en place ») : l'élément à l'antenne va au bout, puis l'heure enchaîne. Les heures à venir ainsi retirées reviennent à H:45.
  - **Une autre heure** part en suivant, devant ce qui reste à venir, et remplace seulement ses propres lignes encore à venir : jamais deux
    fois la même heure en attente.
  - **En entier** : toutes ses lignes, **sans heures fixes** (hors de sa place, un top ferait attendre ou sauter) ; elle enchaîne tout de suite.
  - **Calée sur l'heure** (`atCurrentTime`) : même règle que la reprise en cours d'heure, une ligne expire quand la suivante aurait déjà dû
    commencer, **à l'instant où l'élément à l'antenne laisse la place** (son départ, ou sa reprise, plus son temps d'antenne ; maintenant
    s'il n'y en a pas). Les lignes expirées arrivent dans la playlist en « sautée » avec la note « expiré » : visibles, jamais jouées,
    recyclables. L'heure reprend à la ligne prévue à cet instant, qui part tout de suite ; les heures fixes plus loin dans l'heure sont
    gardées. Une heure entièrement passée est refusée (« chargez-la en entier »).
- Les lignes de log suivent : chargées (1), expirées (3) ; l'heure passe chargée. Le journal dit « chargée à la demande (calée sur
  l'heure | entière) » avec le nombre d'éléments remplacés.

## Complément 2026-11-05 : retirer une heure entière (retour : « pouvoir retirer une heure entière de la playlist principale »)

`RemoveHour` (programmateur, contrat 1.17) : les lignes **à venir** de l'heure de log choisie quittent la playlist, en une seule
modification ; la ligne à l'antenne va au bout, l'historique reste. Les autres lignes (autres heures, insertions à la main, remplissage) ne
bougent pas.

Contrairement à « Vider », **l'heure ne revient pas d'elle-même** : elle reste marquée chargée. Un geste qui vise une heure précise n'a de
sens que s'il tient : rendue au chargement automatique, une heure proche réapparaîtrait sous 30 s. Le remplissage couvre son créneau, et
`LoadHour` la remet à tout moment. Rien à venir pour cette heure : refus écrit, rien ne bouge.

## Complément 2026-11-05 : finir un bloc ne fait pas revenir les mêmes titres

Constat sur une vraie station : sur 14 jours planifiés, trois titres d'une catégorie de 261 passaient 64, 54 et 40 fois, contre 4 en moyenne, toujours
à la même minute de l'heure. Près de la fin d'un bloc, le générateur prenait d'abord un titre qui finit pile dans la fenêtre : le filtre sur la durée
ne laissait que les quelques titres longs, et seule la séparation (3 h) les arrêtait.

- **Décision.** Pour finir le bloc tout de suite, le titre doit aussi être dans la moitié du bassin la moins récemment diffusée (`LogGenerator.FitOldestShare`).
  Sinon le bloc continue normalement, avec un titre qui laisse un reste atteignable. Le titre qui finit pile mais vient de passer ne sert plus qu'en dernier recours dans les règles.
- **Effet.** La précision de l'heure ne change pas (fenêtre, bouche-trou). Les dernières places de bloc se répartissent sur tout le bassin.

- **Regénérer un écran.** Ses anciennes copies dans les heures principales ne comptent plus dans la séparation : elles vont être remplacées. Sinon, chaque regénération signalait « Règles ignorées » à tort sur des écrans qui tiennent les règles.

## Complément 2026-11-08 : régénérer la suite d'une heure chargée (« pouvoir re générer l'heure en cours, actuellement un message nous empêche de le faire »)

**Contexte.** Une heure chargée dans la playlist d'antenne était en lecture seule dans le LOG (« lecture seule ici, elle se modifie dans la playlist
d'antenne ») : après avoir corrigé une horloge, une séquence, une catégorie ou les règles, on ne pouvait pas faire profiter l'heure en cours de la
correction, sauf à tout refaire à la main dans la playlist. « Charger une heure » recharge le log tel qu'il est ; il ne le tire pas à nouveau.

**Décision** : « Régénérer la suite » (contrat 1.26, `POST S/log/hours/{hour}/regenerate-loaded`), pour une heure principale **chargée**, en cours
ou à venir. Deux droits sur la station : `programmation.generer` (c'est une génération) **et** `antenne.heures` (le résultat entre dans la playlist
d'antenne, comme « Charger une heure ») ; audit `log.regenerate-loaded`, refus compris.

**Principe : l'antenne d'abord.** Le geste couvre le chemin simple et sûr. Dès qu'un cas en sort, **rien n'est remplacé** et le refus dit quoi faire,
plutôt que d'ajouter une logique fragile. Réduire ce qui se régénère est acceptable ; un remplacement faux ne l'est pas.

- **Ce qui ne bouge jamais.** L'élément à l'antenne, tout ce qui est déjà passé, et les lignes à venir de l'heure que voici, chacune avec sa raison :
  - **déjà préchargée** dans un player (statut `Loaded`). Le moteur précharge les lignes suivantes dans tous ses players libres, pas seulement
    dans les dernières secondes : avec trois players, les deux lignes qui suivent l'élément à l'antenne, soit souvent plusieurs minutes. Le rejeu
    (`RegenerateLoadedHourAirTests`) le mesure : à 10:12, la suite ne peut partir qu'à 10:20. Ces lignes ne sont jamais retirées d'un player ;
  - qui part dans moins de 20 s (`LoadedHourRegeneration.ImminentGuard`), ou une heure fixe à moins de 45 s (`LoadedHourTail.HardGuard`) :
    son player la précharge 30 s avant et ne se rend à personne ;
  - des **« extraits à venir »** (ADR-0029) dont le moteur a lancé le montage (note « extraits : … », puis montage préchargé), **et les titres
    qu'ils annoncent**, que les extraits soient à venir, à l'antenne ou déjà passés : sinon l'annonce mentirait. Tant que le montage n'a pas
    commencé, la ligne et les titres se régénèrent, et le montage prendra les nouveaux titres ; des extraits sautés n'ont rien annoncé ;
  - ce que l'animateur a **ajouté** (insertion, recyclage, voice track libre : origine « à la main ») ou **déplacé** (l'ordre du log est rompu : la
    plus longue suite de lignes restées dans l'ordre du log est gardée, les autres ont bougé) ;
  - une ligne aux **marqueurs retouchés** (éditeur de mix, VT posé après elle : ses marqueurs diffèrent de sa ligne de log), une **voix
    enregistrée** (ligne voice track, voix posée) et ses **deux voisines** (la voix est calée sur la fin de l'une et le début de l'autre) ;
  - un **écran pub déjà commencé** ou à cheval sur une ligne gardée ; un **écran inséré par son événement** (`InsertList`, hors log de l'heure) ;
    une ligne que le log ne connaît pas ; les bouche-trous ; les **autres heures**.

  C'est la règle de `ClearPending` / `LoadHour` (la ligne à l'antenne va au bout), étendue aux gestes de l'animateur et à ce que le moteur tient déjà.
- **Ce qui est remplacé : un seul bloc, jusqu'à la ligne d'arrêt.** La suite, ce sont les lignes à venir de l'heure, venues du log
  (`LogEntryRow.PlaylistEntryId` relie chaque ligne de log à sa ligne de playlist), qui se suivent à partir de la première remplaçable. Dès
  qu'une ligne de l'heure reste à venir après ce bloc, il **s'arrête à la première ligne à venir qui le suit**, quelle que soit son heure (une ligne
  de l'heure gardée, un ajout à la main, un titre d'une autre heure glissé au milieu) et quoi qu'il y ait de déjà passé entre les deux (une
  commande à heure fixe exécutée à son heure, une ligne sautée : sans temps d'antenne). C'est la **ligne d'arrêt** (`LoadedHourTail.StopEntry`) :
  elle et tout ce qui vient après elle dans l'heure gardent leur place **et leur heure** ; l'aperçu le dit (« La suite s'arrête à 12:41:10,
  avant « … » (ajouté à la main) : les 6 éléments de l'heure qui suivent ne changent pas »). Sans ligne de l'heure après le bloc, un ajout à la
  main ou une ligne d'une heure précédente qui le suit l'arrête aussi ; une ligne d'une heure suivante le laisse aller à la fin de l'heure.
  *Pourquoi* : la première version gardait les lignes du milieu « à leur rang » et tirait l'horloge jusqu'à 60:00 ; une ligne gardée occupait
  alors son temps **en plus** de la suite tirée (heure finie à 11:07:03 au lieu de 11:00:01, deux jingles de :40, un flash à heure fixe gardé et
  tiré une seconde fois). La seconde version ne s'arrêtait que devant une ligne de l'heure ou un ajout collés au bloc : un titre de l'heure
  suivante glissé au milieu, ou une commande déjà exécutée entre deux lignes à venir, laissaient la suite aller jusqu'à 60:00 par-dessus les
  lignes gardées (fin d'heure 11:03:53 → 11:39:44). Réserver le temps de chaque ligne gardée dans le générateur demandait de savoir à quel
  créneau chacune répond (une insertion à la main n'en a pas) : non retenu.
- **La suite tombe juste avant la ligne d'arrêt, sinon rien n'est remplacé.** Elle part à l'instant où ce qui joue, et ce qui est gardé devant,
  laisse la place (`LoadedHourTail.ResumeUtc`), et s'arrête au départ prévu de la ligne d'arrêt (`UntilUtc`), ou à la fin de l'heure. Le
  générateur déroule l'horloge depuis le top **à blanc** jusqu'au départ (`ResumePoint.AtMs` : les lignes qui partiraient avant sont du passé,
  ni placées, ni comptées, ni écrites dans l'historique), tire la suite, et **s'arrête** à `ResumePoint.UntilMs` : un remplissage vise l'arrêt
  s'il tombe avant son repère ; rien ne part à l'arrêt ou après, **ni ne le déborde de plus de 10 s** (`ResumePoint.StopLateMs`), qu'il vienne
  d'un remplissage, d'un créneau Tirage, d'une séquence ou d'un élément. Puis la suite est mise à sa place dans une copie de la playlist : si
  elle finit plus de 15 s avant la ligne d'arrêt ou plus de 10 s après (`LoadedHourTail.StopShift`, `StopEarly`, `StopLate`), **refus** :
  « la suite tirée ne tombe pas juste avant « … » (12:24:45) : elle finirait 0:35 avant elle : rien n'a été remplacé. Retirez ou déplacez
  cette ligne gardée, ou régénérez une fois qu'elle sera passée ». Une horloge faite de créneaux Tirage sans remplissage avant la ligne d'arrêt
  est donc souvent refusée : elle ne peut pas ajuster sa durée. Avant un arrêt, les écrans à venir par leur événement ne sont pas retirés du
  temps à remplir : l'arrêt est une projection de la playlist qui ne les compte pas encore (ils décaleront tout de la même façon, ancienne ou
  nouvelle suite). Sans arrêt, la suite garde leur temps aux écrans que leur événement insérera **encore** (tir à partir de maintenant,
  `ResumePoint.NowMs`) ; un écran qui tire avant la reprise, pendant ce qui joue ou les lignes préchargées, prend sa place à la reprise : il
  passera avant la suite, qui doit lui laisser son temps (sinon le dernier titre de l'heure était coupé au top de 2 minutes). Les heures fixes
  et souples de l'horloge tombent à leur place quelle que soit la durée réelle de ce qui a déjà joué.
- **Heures fixes ; heure jouée avant son heure.** Une heure à venir dont rien n'est encore passé est tirée depuis son top et **garde son top à
  heure fixe**, même avec une horloge sans repère à :00 (horloges importées de mAirList, « TOP HORAIRE » en premier élément) : sa première ligne
  tirée part à son top en heure fixe, comme au chargement (les lignes tirées sont numérotées après celles du log, la règle « première ligne de
  l'heure » du chargeur ne les voit pas). Dans une heure commencée, seule une heure fixe **strictement antérieure** au départ de la suite (spot ou écran qui la rouvre)
  perd son heure et part à son tour, sans couper ; une heure fixe à venir garde la sienne. Une heure qui joue (ou jouera) **avant son heure**
  (chargée « en suivant », sans ses heures fixes) est **refusée** : la régénérer la ramènerait à son top et à ses repères et l'antenne
  attendrait l'heure prévue (« l'heure de 13:00 passe avant son heure … : rien n'a été remplacé. Laissez-la jouer telle quelle, ou retirez
  ses lignes à venir et rechargez-la à son heure »).
- **Spots, infos, écrans : jamais perdus, jamais deux fois.** Les spots et infos du log de l'heure (hors écrans) sont reconnus par leur
  **élément et leur rang** parmi les occurrences de cet élément dans l'heure (le même flash à :00 et à :30 : rangs 0 et 1), pas par leur
  créneau d'horloge (les créneaux sont recréés à chaque enregistrement de l'horloge). Ceux de la suite doivent être replacés : pas encore
  diffusés, ils ne sont jamais laissés « au passé » par le déroulé à blanc (ils ouvrent la suite). Si le nouveau tirage n'en replace pas un :
  - la nouvelle horloge le place **à coup sûr** (élément fixe d'un créneau, spot réservé par une campagne) mais pas avant l'arrêt : un second
    tirage lui garde son temps avant l'arrêt (`ResumePoint.StopReserveMs`) ; s'il manque encore, **refus** (« « Spot » de la suite ne retrouve
    pas sa place avant « … » (12:24:45), la ligne gardée qui arrête la suite : rien n'a été remplacé. Retirez ou déplacez cette ligne gardée… ») ;
  - la nouvelle suite place à sa place **un autre spot ou une autre info de la même catégorie, tirés dans la catégorie** (créneau Tirage d'une
    catégorie de spots, promo tournante) : c'est la rotation de la catégorie, pas une perte, pas de refus ;
  - sinon la nouvelle horloge **ne le prévoit plus** (horloge modifiée, ou autre horloge dans la grille, sans lui) : **refus**, avec ou sans
    ligne d'arrêt (« « Sponsor » de la suite n'a plus de place dans ce qui reste de l'heure (la nouvelle horloge ne le prévoit plus) : rien n'a
    été remplacé ; retirez de la playlist d'antenne ce qui ne doit plus passer, ou vérifiez l'horloge »). Jamais de spot retiré en silence.

  Tous les autres (déjà diffusés, même en avance sur leur heure prévue, à l'antenne, sautés, gardés, retirés de la playlist) **ne sont jamais
  tirés une seconde fois** (`ResumePoint.AlreadyThere`, sans prendre de temps). Un écran pub de l'heure entièrement dans la suite est recopié
  à son créneau (sa liste fait foi) et ses lignes de liste sont reliées aux **nouvelles** lignes de playlist (as-run → liste d'origine) ; si la
  nouvelle horloge ne le recopie plus (aucun créneau Écran), refus « ne le prévoit plus » ; si elle le recopie mais pas avant l'arrêt, refus
  « ne retrouve pas sa place avant… ». Les séparations comptent ce qui a **vraiment** été diffusé (joué ou à l'antenne : jamais une ligne
  sautée ou expirée) et ce qui reste dans la playlist ; le plafond par catégorie (`MaxPerHour`) ne compte que ce qui passe dans l'heure ; les
  lignes remplacées sortent de l'historique.
- **Aperçu, jeton, confirmation.** `confirmed: false` n'écrit rien et dit tout : à partir de quand et jusqu'où, combien de lignes, avec quelle
  horloge, ce qui reste en place et pourquoi (phrases communes `LoadedHourRegeneration.Question` / `Detail`), et un **jeton d'aperçu**
  (`previewToken`, « première ligne remplacée-empreinte »). L'empreinte couvre l'heure, la version de son log, l'horloge et la séquence de la
  grille, la fin de la suite, la ligne d'arrêt et les lignes de l'heure après le début de la suite gardées par un geste ou une règle (ajout,
  déplacement, retouche, voix ; avec leur raison « geste », même une fois préchargées). Ce que le seul passage du temps fait bouger (ligne à
  l'antenne, lignes préchargées ou imminentes devant la suite, montage d'extraits, écran commencé) n'y entre pas. Le poste renvoie ce jeton
  avec la confirmation, qui est refusée (`LoadedHourRegeneration.PreviewChanged`), rien ne bouge, si l'empreinte a changé (ligne retouchée,
  ajoutée ou déplacée, horloge réenregistrée) **ou si la suite relue commence avant la première ligne remplacée de l'aperçu** : une insertion
  devant la suite (à la main, ou un écran qui tire entre l'aperçu et la confirmation) fait rendre au moteur le player d'une ligne préchargée,
  qui redevient remplaçable ; une ligne affichée « gardée » à l'aperçu n'est jamais remplacée à la confirmation. Seul un glissement vers
  l'arrière (un enchaînement : la suite commence plus tard) est accepté, et la confirmation repart de l'instant relu (`Splice` vérifie toujours
  la playlist relue). Sans jeton (appel direct de l'API) : pas de comparaison. L'aperçu ne lance pas le tirage (ni verrou, ni attente) : une
  suite qui ne tombe pas juste, ou un spot qui ne retrouve pas sa place, ne se découvrent qu'à la confirmation, refusée en clair.
- **Verrous et instant.** La lecture se fait sous le verrou du chargeur (`LogLoader._gate`), « maintenant » relu **une fois le verrou pris**. Le
  tirage se fait **hors de ce verrou** (la boucle de la station, chargement H:45 et remplissages, n'attend pas un tirage) et sous le verrou de
  génération (5 s d'attente, 409 sinon : jamais avec la génération de la nuit ou un autre poste). Le remplacement reprend le verrou du chargeur,
  relit « maintenant », revérifie qu'aucun studio n'a pris l'antenne, et ne se fait que si rien n'a bougé : log de l'heure à la même version et
  toujours chargé, suite toujours au même endroit avec les mêmes lignes, chacune encore en attente (pas préchargée entre-temps) et
  **identique** (empreinte : élément, fichier, marqueurs, fondu, voix posée, baisse, heure imposée, origine, heure de log ; note de montage pour
  des extraits), même ligne d'arrêt (la même première ligne à venir après la suite), rien glissé devant, aucun montage d'extraits lancé devant
  la suite, même ligne à l'antenne, départ de la suite décalé de 2 s au plus (`LoadedHourTail.MaxShift`). Sinon refus, rien n'a changé. Le
  remplacement retire et ajoute **en une seule modification** de la playlist.
- **La playlist, puis le log, sans annulation entre les deux.** Une fois la playlist modifiée, le log s'écrit quoi qu'il arrive à la requête
  (`CancellationToken.None`), et même si un abonné de la playlist lève une exception : lignes remplacées retirées, suite chargée (état 1,
  reliée à sa ligne de playlist ; emplacement voice track vide retiré comme au chargement, avec son incident), ordre = ce qui n'est plus à venir
  dans l'ordre d'avant, puis ce qui est à venir dans l'ordre de la playlist ; version +1, auteur et poste (ADR-0031), horloge et séquence de la
  grille, conflits de la suite et une note « Suite de l'heure régénérée le … par … », **ajoutés** aux conflits déjà écrits : les conflits des
  lignes jouées ou gardées restent, renumérotés ; ceux des lignes remplacées et la durée sont retirés ; parmi les conflits sans ligne, seules
  les notes (gestes à la main, régénérations précédentes) restent, les diagnostics d'heure (campagne non placée, écran non inséré, source
  vide…) pouvant porter sur la suite remplacée sont retirés et recalculés par le nouveau tirage pour ce qui reste de l'heure. La **durée** de
  l'heure (`PlannedMs`, `DeltaMs`, conflit de dépassement ou de manque) est celle de la **playlist** telle qu'elle jouera, lignes gardées
  comprises, avec les écrans que leur événement insérera encore à l'instant du remplacement (un écran tiré entre la lecture et le remplacement
  est déjà dans la playlist : il ne compte pas deux fois) **placés à leur instant de tir** comme InsertList (à la première fin de ligne après le
  tir ; un repère souple absorbe ce qui passe avant lui, une heure fixe ne bouge pas ; les placements AfterNext et AtTime sont projetés comme
  AfterCurrent : l'ordre peut différer d'une ligne, pas la durée), et non celle du plan tiré. Un log qui ne peut pas être écrit après coup est
  signalé (message) sans rien défaire à l'antenne : c'est elle qui fait foi. L'audit s'écrit dans un `finally`, échecs compris.
- **Télécommande et studio local.** La playlist régénérée est celle du serveur. Quand un studio tient l'antenne, sa playlist est sur son poste
  (copie prise à la prise d'antenne, jamais réalimentée par le serveur) : le serveur refuse, en clair (« l'antenne est tenue par le studio « X » :
  … Rendez l'antenne au serveur, puis régénérez. »), que le studio soit ce poste ou un autre — comme `LoadHour` ; vérifié avant le tirage **et**
  au remplacement. Serveur sans chargement automatique (`--no-autoload`) : refus écrit.
- **Poste.** Dans Programmation › LOG, le bouton « Régénérer l'heure » devient « Régénérer la suite » sur une heure chargée qui n'est pas passée ;
  il demande l'aperçu, affiche la confirmation (rouge) écrite par le serveur, renvoie le jeton de l'aperçu, puis relit l'heure ; un refus du
  serveur s'affiche tel quel. Grisé, avec la raison : sans le droit « Générer » ou sans le droit de charger les heures (le droit manquant est
  nommé), ou face à un serveur de moins de 1.26 (« ce serveur est trop ancien… »).

**Limites connues, assumées.**
- Une ligne gardée au milieu de l'heure arrête la suite ; les lignes préchargées retardent son départ de quelques minutes ; une horloge sans
  remplissage avant l'arrêt est souvent refusée. On retire la ligne gardée, ou on régénère une fois qu'elle est passée.
- Rang des spots et infos : si la nouvelle horloge ajoute une occurrence d'un même élément **plus tôt** dans l'heure (un flash de plus à :05
  quand l'heure en avait un à :00, déjà passé, et un à :30, à venir), les rangs se décalent : l'occurrence ajoutée, avant la reprise, prend le
  rang du flash de :30 et ouvre la suite, puis celui de :30 passe aussi. Le même flash passe alors **deux fois** dans la suite (jamais une
  ligne déjà diffusée). Cas rare (horloge modifiée en cours d'heure) ; l'aperçu ne tire pas et ne peut pas l'annoncer : vérifier le LOG de
  l'heure après une régénération qui suit une modification d'horloge de ce genre.
- Un spot déjà diffusé et sauté par la suite peut laisser un court trou avant un repère souple (le remplissage qui le précède lui gardait son
  temps) ; le bouche-trou de l'automation le couvre.
- L'aperçu est une lecture : entre l'aperçu et la confirmation, l'antenne avance. Si la suite a seulement glissé dans le temps (mêmes lignes,
  même ordre, même horloge), le jeton reste valable et le tirage repart de l'instant relu.

**Conséquences.** Contrat 1.26 côté serveur et côté poste (`LoadedHourRegenerationRequest(Confirmed, PreviewToken)`, `LoadedHourRegenerationDto`
avec `UntilUtc`, `Untouched`, `PreviewToken`, `LoadedHourRegeneration.Permissions`). Serveur : `LoadedHourTail` (lecture de la playlist, arrêt,
empreintes, `StopShift` et remplacement, purs), `LogGenerator.GenerateHour(…, resume)` avec `ResumePoint(AtMs, MustKeep, Counts, UntilMs,
AlreadyThere, StopReserveMs, NowMs)`, `HourTiming.Apply(…, startMs, measureEnd)`, `SchedulingService.PlanLoadedTailAsync` (et `GridForHourAsync` avec
l'empreinte de l'horloge), `LogLoader.RegenerateLoadedHourAsync` (horloge passée en fonction, relue sous verrou ; studio relu au remplacement).
`LogLoader.HandoverUtc` prend la ligne **entrante** pendant un enchaînement (deux lignes « à l'antenne ») : « Charger une heure » calée en
profite. Tests : `LoadedHourTailTests` (reprise et arrêt du générateur, rien au passé dans les séparations, spot jamais perdu, lecture de la
playlist et arrêt, préchargées, extraits à venir, ligne déplacée, écrans, remplacement, antenne qui a bougé), `RegenerateLoadedHourTests`
(élément à l'antenne, joués, ajout à la main et heure suivante intacts, suite calée sur :20 et :40, log et audit, seconde régénération, lignes
retouchées, ligne imminente, refus, heure à venir, plafond par catégorie), `RegenerateLoadedHourReviewTests` (première relecture : fin d'heure de
la playlist avec lignes gardées, heure fixe gardée non retirée, top d'une heure à venir, heure fixe en tête de suite, même élément à deux
créneaux, ligne sautée, retouche pendant le tirage, annulation après remplacement), `RegenerateLoadedHourSecondReviewTests`,
`RegenerateLoadedHourEventScreenTests` et `RegenerateLoadedHourStopGeneratorTests` (seconde relecture : créneaux Tirage qui débordaient, titre
d'une autre heure et commande exécutée au milieu de l'heure, spot suivi d'une ligne gardée, spot diffusé en avance, écran à venir avant un
arrêt, heure jouée avant son heure, horloge réenregistrée entre aperçu et confirmation, abonné qui lève, studio pris pendant le tirage), `RegenerateLoadedHourThirdReviewTests` (troisième relecture, vrai moteur : top
d'une heure à venir avec une horloge sans repère à :00, écrans par événement tirés pendant les lignes préchargées et durée écrite au log,
spot tiré dans une catégorie, jeton à travers un enchaînement, conflits gardés, régénérations successives),
`RegenerateLoadedHourFourthReviewTests` (quatrième relecture : spot fixe que la nouvelle horloge ne prévoit plus, suite jamais élargie devant
l'aperçu par une insertion ou un écran, ligne gardée par un geste qui se précharge, diagnostics d'heure recalculés, durée avec les écrans),
`RegenerateLoadedHourAirTests` (vrai moteur : préchargées intactes, enchaînement sur la suite tirée, top suivant à l'heure),
`ScreensInHourServiceTests` (écrans recopiés et reliés aux nouvelles lignes), API (deux droits, aperçu sans trace, jeton, studio local, audit,
chargeur partagé de la station). Poste : `LoadedHourRegenerationTests` (geste, droits, serveur trop ancien, aperçu, jeton renvoyé, confirmation,
refus, heure passée) et `RegenerateLoadedHourTests` (headless : bouton, confirmation dans la fenêtre, relecture, magasin de l'API devant un faux
serveur 1.25 / 1.26).

## Complément 2026-11-09 : génération longue suivie en tâche de fond (« le poste abandonne au bout de 15 s et affiche « refusée » alors que le serveur génère »)

**Constat.** Le 09/11 vers 12:28, Programmation › Générer, toutes les listes du 09/11 au 30/11 (22 jours, 515 heures à régénérer, « Écraser les
heures planifiées » et « Garder les heures modifiées à la main »). Au bout de 15 s, le poste écrit en rouge « Génération refusée : The request was
canceled due to the configured HttpClient.Timeout of 15 seconds elapsing. ». Le serveur, lui, a tout généré : 1545 heures (515 × 3 listes) en 64 s,
audit `log.generate` « ok » (« toutes les listes … : 1545 h, 271 erreur(s) »). Le message est faux et pousse à relancer.

**Cause.**
- Le client de l'API du poste a un délai global de 15 s (`ApiClient`, `_http.Timeout = timeout ?? 15 s`) ; `ApiLogStore.GenerateAsync` faisait un
  appel ordinaire sur `POST S/log/generate`, qui génère toute la période **dans la requête**. Au-delà de 15 s, HttpClient annule, et
  `GenerateViewModel.RunAsync` écrivait « Génération refusée : » devant n'importe quelle exception, ce message anglais compris.
- Le serveur a continué par hasard : la route ne passait pas `RequestAborted` à `SchedulingService.GenerateAsync` et l'audit était écrit après.
  Rien ne le garantissait ni ne le disait. Une seconde génération lancée pendant la première attendait le verrou de génération 15 s, soit le délai
  du poste : le poste aurait encore écrit « délai dépassé » au lieu de « génération en cours ».
- Un mandataire peut couper une requête longue : notre Traefik n'a pas de limite de lecture, mais un ingress-nginx coupe à 60 s par défaut. Une
  requête synchrone ne peut pas porter une génération de plusieurs minutes, quel que soit le délai du poste.

**Décision : génération suivie en tâche de fond (contrat 1.27).** Retenue plutôt qu'un simple délai long, parce qu'elle seule survit à un
mandataire qui coupe, à un poste fermé ou sans réseau, et donne un avancement vrai.
- **Serveur** (`GenerationJobs`, comme les scans) : `POST S/log/generate/jobs` prend le verrou de génération (5 s d'attente au
  plus, moins que le délai d'un poste), lance la génération et rend **202** avec son état (`GenerationJobDto`) sans attendre la fin.
  `GET S/log/generate/jobs/{id}` la relit ; `GET S/log/generate/jobs/current` rend celle en cours, sinon la dernière terminée (gardée une heure),
  **204** sans rien. `jobToken` (choisi par le poste) : la même demande renvoyée rend la même génération (réponse perdue, rejeu), jamais une seconde.
- **Avancement vrai** : heures parcourues sur heures à parcourir (heures de la période × listes), liste en cours (« Écran pub H15 (1/3) »), dernière
  heure tirée, étape : lecture de la grille, de la médiathèque et de l'historique, tirage **heure par heure**, écriture de la liste (une transaction
  par liste, l'étape la plus longue après le tirage), recalcul de la durée des heures principales gardées. `SchedulingService.GenerateHeldAsync`
  (verrou déjà tenu) et `GenerationOptions.Progress` ; `GenerateAsync` prend le verrou puis l'appelle, rien ne change pour la nuit ni la CLI.
- **Jamais liée à la requête** : seul l'arrêt du serveur l'interrompt. La liste en cours n'est alors pas écrite (transaction), les listes
  terminées le restent, et l'erreur le dit (« « Écran pub H15 », « Écran pub H45 » ont été écrites, « Liste principale » n'a pas été modifiée »).
  L'audit `log.generate` est écrit par la génération à sa fin, réussie ou non (même texte qu'avant, durée en plus).
- **Une seule génération à la fois, refus clair et immédiat** : 409 avec le code stable `generation_busy` (`ApiErrorCodes.GenerationBusy`) et
  `TrackedGeneration.Busy` : « Une génération est déjà en cours pour cette station : lancée par admin (10.1.2.3) à 12:28:03, 412 heures sur 1545
  (Liste principale). Attendez qu'elle se termine : elle se suit dans Programmation › Générer. » Pour un verrou tenu par la nuit ou la ligne de
  commande, la phrase du verrou (« génération automatique depuis 03:30:02 UTC »). Même refus, tout de suite, sur `POST S/log/generate`,
  « Régénérer l'heure » (dont le verrou s'attend désormais 5 s au lieu de 15) et la confirmation de « Régénérer la suite ».
- **Ancienne route** (`POST S/log/generate`) : même file que la génération suivie ; le poste de moins de 1.27 attend la fin dans la requête et
  reçoit le même rapport, mais la génération va au bout s'il coupe.
- **Poste** : `ILogStore.TracksGenerations`, `RunGenerationAsync`, `CurrentGenerationAsync`, `FollowGenerationAsync`. `ApiLogStore` lance avec un
  jeton, relit l'état chaque seconde (lecture en mémoire), reprend la liaison quand elle tombe (« Liaison perdue avec le serveur : la génération
  continue de son côté, nouvel essai… ») pendant 10 min, renvoie la même demande quand la réponse au lancement se perd (1 min). Le dialogue
  Générer montre une **barre mesurée** avec la liste et l'heure, peut se **fermer** sans rien arrêter (le LOG le dit, et se relit à la fin), et
  **retrouve** à la réouverture une génération en cours (lancée par ce poste avant une coupure ou par un autre), sinon rappelle la dernière.
  Un 409 pendant la génération suivie d'un autre : le poste la suit et montre son rapport (« Génération lancée par mael à 12:28:03, terminée :
  … »), sans rien relancer. « Générer la journée » du LOG suit de la même façon, dans la barre du LOG.
- **Ce que dit le poste** : à la fin, le vrai rapport (heures générées, conflits regroupés), puis le LOG relit les heures. « Génération refusée »
  seulement pour un refus du serveur (rien n'a été lancé : 409, droits, demande invalide). Une génération arrêtée en route : « Génération
  interrompue sur le serveur : … » avec ce qui est écrit. Quand le poste ne sait pas (pas de réponse, liaison perdue trop longtemps, serveur
  redémarré, session expirée) : jamais « refusée », un message orange (`TrackedGeneration.Unknown`, `Lost`, `SessionLost` : « Le serveur n'a pas
  répondu à temps : il continue peut-être la génération de son côté. Les heures sont relues ; vérifiez-les dans un instant avant de relancer. »)
  et une relecture automatique (heures du LOG, aperçu du dialogue).
- **Compatibilité** : poste 1.27 face à un serveur 1.26 : l'ancienne route, avec un délai de 30 min au lieu de 15 s (`LegacyGenerationLimit`),
  avancement indéterminé ; pas de réponse, coupure ou 502 / 504 d'un mandataire : le message « peut-être » ci-dessus ; 409 : refus. Poste 1.26
  face à un serveur 1.27 : l'ancienne route marche comme avant (même rapport, même audit), le refus d'une seconde génération arrive tout de suite,
  et une coupure n'arrête plus rien.

**Alternatives écartées.**
- Seulement un délai propre à l'appel, une barre indéterminée et un message juste : ne survit pas à un mandataire qui coupe à 60 s ni à un poste
  fermé, ne dit pas où en est la génération, et une seconde génération ne sait pas qui tient la station. Gardé comme repli face à un serveur 1.26.
- Avancement par le WebSocket de la station : une génération se suit depuis la Programmation même quand ce poste ne relie pas l'antenne, et une
  interrogation chaque seconde (lecture en mémoire) suffit, survit aux coupures et ne demande rien de plus au WebSocket. À la fin, le message
  `sync` (ADR-0048) relit déjà le LOG des autres postes.
- État de la génération en base : une génération ne survit pas au redémarrage du processus (transaction par liste) ; l'état en mémoire suffit,
  comme pour les scans. Le verrou en base (bail d'une heure) reste la protection entre processus.
- Annuler la génération quand la requête tombe : une génération coupée au milieu laisse des listes écrites et d'autres non. Elle ne s'arrête
  qu'avec le serveur.
- Mettre une seconde génération en file : elle partirait plus tard sans que personne la voie ; refus clair à la place.
- Bouton « Arrêter » : non demandé, et une génération arrêtée laisse une période à moitié tirée. Écarté pour l'instant.

**Autres appels longs du poste, revus le même jour.**
- « Régénérer l'heure » : une heure, rapide, mais le verrou s'attendait 15 s : refus immédiat pendant une génération suivie, sinon 5 s ; sans
  réponse dans le délai, l'heure est relue (`GenerationOutcome.HourUnknown`), jamais « refusée ».
- « Régénérer la suite » : verrou de 5 s et pas d'annulation après le remplacement (déjà le cas) ; une confirmation sans réponse relit l'heure
  (`GenerationOutcome.TailUnknown`).
- Voice track (dépôt multipart) : plus de délai de 15 s, borne de 10 min (`ApiClient.MultipartLimit`) : un dépôt enregistré juste après le délai
  était dit en échec, puis redéposé en double.
- Sans ce défaut : ajout de fichiers (flux sans délai global, avancement), téléchargements (piges, médias, export CSV : flux, reprise), scans
  (administration web, tâche de fond), import et export d'une heure, copie de journée, suppression et rangement de médias (une transaction, quelques secondes).

**Limites connues.**
- Serveur redémarré pendant une génération : son état est perdu, le poste dit qu'il ne la connaît plus et relit les heures ; un verrou laissé
  par un processus tué bloque jusqu'à son bail (1 h), comme avant.
- Base SQLite (tests, petites installations) : la génération tient l'unique écrivain pendant chaque liste ; MariaDB n'a pas cette limite.

**Conséquences.** Contrat 1.27 côté serveur et côté poste (`GenerationRequestDto.JobToken`, `GenerationJobDto`, `GenerationJobState`, `GenerationStep`,
`TrackedGeneration`, `ApiErrorCodes.GenerationBusy`). Serveur : `GenerationJobs`, `SchedulingService.GenerateHeldAsync` et `Holder`,
`GenerationOptions.Progress`, `GenerationStepReport`, `RegenerateHourAsync(…, lockWait)`, trois routes (table `OldRoleRoutes`), journal de la
génération dans le journal du serveur. Poste : `GenerationProgress`, `GenerationInProgressException`, `GenerationInterruptedException`,
`GenerationOutcomeUnknownException`, `GenerationOutcome`, `ApiLogStore` (suivi, repli 1.26), `DemoLogStore` (même suivi), `GenerateViewModel`
(`OpenAsync`, barre mesurée, message orange, dernière génération), dialogue fermable, LOG. Tests : serveur `GenerationJobsTests` (avancement
heure par heure, requête coupée, refus immédiat, jeton, verrou tenu ailleurs, arrêt du serveur en route) et `GenerationJobsApiTests` (202 puis
lecture, 409 `generation_busy` sur les trois routes, poste 1.26, poste qui abandonne au bout de son délai, 404, droits) ; poste
`LongGenerationTests` (le cas du 09/11 devant un faux serveur, qui échouait avant le correctif avec le message exact, serveur 1.26 muet ou
coupé, suivi 1.27 heure par heure, liaison perdue, génération inconnue, réponse de lancement perdue, génération d'un autre suivie, verrou de la
nuit, génération interrompue, réouverture, régénérer l'heure sans réponse, autres écritures longues, dialogue headless).

**Relecture du 2026-11-09 (avant fusion).**
- **Arrêt du serveur en pleine liste.** Une heure nouvelle ne touche pas la base avant l'écriture de la liste : l'arrêt n'était vu qu'au
  `SaveChangesAsync` de fin de liste (sonde : 115 heures encore tirées après l'ordre d'arrêt). En production (515 heures, une vingtaine de secondes
  par liste), l'attente d'arrêt rendait la main génération « en cours » et verrou en base pour son bail d'une heure : générations refusées en 409
  alors que rien ne tournait, génération de la nuit en échec, remplissage des heures vides avant chargement bloqué. Désormais la boucle des heures
  (et celle du recalcul des heures principales) contrôle l'annulation à chaque heure ; l'API arrête les générations **avant** Kestrel, si bien
  que l'ancienne route qui attend une génération répond aussitôt ; si une génération tarde malgré tout au-delà de 5 s (`GenerationJobs.StopWait`),
  elle est dite interrompue et son verrou est rendu quand même. Mesures : 18 à 20 ms pour arrêter une génération en pleine liste, 13 à 14 ms pour
  l'arrêt complet de l'API avec une génération en cours et un poste 1.26 qui l'attend. Après l'écriture du recalcul, les marques d'intégration des
  écrans vont au bout (un arrêt à cet endroit laisserait un écran inséré deux fois).
- **Plage d'heures en une seule génération.** « De 06:00 à 10:00 pendant 7 jours » faisait une génération par jour, qui continuait à lancer les jours
  suivants la fenêtre fermée, sans trace, et s'arrêtait sans trace si le poste quittait. `GenerationRequestDto.HourFrom` / `HourTo` (heures locales de
  la station, fin incluse) : une seule génération côté serveur pour toute la demande. Face à un serveur 1.26 (qui ne connaît pas la plage), le poste
  garde une requête par jour ; fermer la fenêtre laisse finir le jour en cours, ne lance pas les suivants et le dit dans la barre du LOG.
- **Un seul dialogue par génération.** Rouvrir « Régénérer… » pendant une génération retrouve le même dialogue : une seule interrogation du serveur,
  quel que soit le nombre de fermetures.
- **Une autre génération tenait la station.** Le poste la suit toujours jusqu'à sa fin, mais ne présente plus son rapport comme celui de
  l'utilisateur : « Votre génération n'a pas été lancée (une autre était en cours) : relancez-la si besoin. Génération lancée par … , terminée : … »,
  puis l'aperçu est recalculé.
- **Refus pendant le suivi.** Un 403 pendant le suivi (code du téléphone redemandé, droit retiré) n'a rien refusé : message orange (« Le serveur ne
  laisse plus ce poste suivre la génération (…) : elle continue peut-être de son côté… ») et relecture, jamais « refusée ».
- **Borne.** 62 jours au plus par génération lancée par un poste (`TrackedGeneration.MaxDays`) : 400 avec `TrackedGeneration.TooLong` sur
  `POST S/log/generate/jobs` et `POST S/log/generate` ; le dialogue grise l'aperçu et la génération au-delà et le dit. La génération nocturne et la
  ligne de commande ne passent pas par cette borne (elles ont les leurs).
- **Jeton.** Le même jeton n'est rapproché que d'une demande identique : le même jeton avec une autre demande lance (ou se voit refuser) une autre
  génération, jamais l'ancienne. La démonstration ne laisse plus une génération « en cours » pour toujours quand elle échoue.
- Tests : `GenerationJobsTests` (arrêt en pleine liste de 120 heures : aucune heure tirée après l'ordre, verrou rendu, rien d'écrit, arrêt en moins
  d'une seconde ; génération qui tarde : verrou rendu quand même ; plage d'heures ; 62 jours ; jeton et demande), `GenerationJobsApiTests` (arrêt
  complet de l'API pendant une génération ; 400 au-delà de 62 jours sur les deux routes) ; poste : `LongGenerationTests` (403 pendant le suivi,
  génération d'un autre, plage d'heures en une requête, jour par jour face à un serveur 1.26 puis fenêtre fermée, 62 jours, démonstration en échec,
  dialogue rouvert pendant la génération).

## Complément 2026-11-11 : heure libre (« heure custom », « si l'émission finit à 21h20, il faut que ça joue le son de 21h20 et pas le top horaire »)

**Constat.** Une heure faite à la main pour une émission longue : top, promo, titre, promo, puis l'émission de 59:15 qui part à +04:05 et finit
à +63:20. Le chargement de l'heure suivante (H:45) y met son top en heure fixe : à l'heure pile, le moteur coupe l'émission en fondu et joue le top,
puis toute l'heure suivante. Ni un top souple (le bouche-trou n'est demandé que devant une heure fixe, l'heure suivante partirait sur son top avec
trois minutes de retard), ni un report du top à la fin projetée ne donnent ce qui est demandé : l'heure suivante doit reprendre **calée sur
l'heure**, sur ce qu'elle prévoyait à l'instant où l'émission finit.

**Décision : l'heure libre, un geste explicite sur une heure planifiée (tranche 1, contrat 1.29).**
- **Modèle.** `LogHours.IsFree` (non nulle, défaut 0, liste principale seulement ; migration `LogHourFree` et son pendant SQLite). Jamais posé par
  le serveur. Pas de nouvel état d'heure.
- **Marquer** (`SchedulingService.SetHourFreeAsync`, `PUT S/log/hours/{hour}/free`, droit `programmation.log`, audit `log.hour.free`) : heure
  planifiée seulement (409 chargée ou passée ; le marquage d'une heure chargée viendra en tranche 3). L'heure libre part à son top ; ses heures
  fixes et souples internes (lignes d'indice 1 et plus) sont retirées au marquage, de nouveau après toute édition (import compris, `EditAsync`) et
  au chargement par sécurité. Démarquée, elle redevient ordinaire, les heures retirées ne reviennent pas ; « Régénérer l'heure » recrée la ligne
  `LogHours`, donc `IsFree` retombe à faux. Son conflit « heure trop longue » devient une information (`HourOverrun`, gravité Info,
  `FreeHourRules.Overrun` : « Heure libre : elle dure 63:20 et passera en entier. L'heure suivante reprendra à 21:03:20, sur ce qui est prévu à cet
  instant. »), dans `EditAsync` et `RetimeMainHoursAsync`. Une heure libre plus courte que 60:00 garde son conflit : le top suivant part à son heure.
- **Antenne : une seule porte, `LogLoader.LoadCoreAsync`** (chargement automatique H:45, « Charger l'heure suivante », retour après « Vider »).
  Heures libres qui comptent : celles des lignes à l'antenne ou en attente, et celles chargées dans la même passe (une requête, seulement quand il y a
  une heure à charger). Aucune : le chemin d'avant, rien d'autre ne s'exécute. Sinon, pour l'heure Y à charger, la playlist est projetée
  (`ProjectBeforeHour`) depuis l'instant où la ligne à l'antenne laisse la place, ligne par ligne avec `AirTime.NextStartAt`, jusqu'à la première ligne
  prévue après Y (le prédicat de `Playlist.InsertHour`) : fin de la dernière ligne d'une heure libre placée avant Y, et `resumeAt`, fin de tout ce qui
  passe avant Y. **La règle ne s'applique que si l'heure libre elle-même doit finir après Y:00** (écart au plan, voir plus bas) et `resumeAt > Y:00` :
  - **Y ordinaire** : calée sur `resumeAt`. Les lignes dont la suivante aurait déjà commencé (`FreeHourRules.ExpiredCount`, la règle de la reprise à
    froid) passent à l'état 3 avec la note « non diffusé : heure libre de 20 h jusqu'à 21:03:20 », ne sont jamais insérées, et un incident
    `programmation` les nomme, spots compris (« Heure libre de 20 h jusqu'à 21:03:20 : l'heure de 21 h reprend à 21:03:20 sur « Titre » ; ne passent
    pas (2) : « Top », spot « Annonceur — Spot » »). La ligne prévue à cet instant part à la suite, du début de son fichier : toute heure imposée déjà
    passée à `resumeAt` est retirée (le top implicite de la position 0 et l'heure reportée d'un emplacement voice track vide compris) ; les heures
    fixes et souples plus loin restent. **Heure entièrement couverte** (émission de 2 h) : toutes ses lignes passent à l'état 3, rien n'est inséré,
    ses écrans intégrés sont marqués, l'heure d'après est calée à son tour.
  - **Y libre elle aussi** : chargée en entier, à la suite, sa première ligne sans heure imposée, rien n'expire.
  - **Pas de silence** : la ligne de reprise est une ligne ordinaire, la suivante dans la playlist dès H:45, préchargée et enchaînée au segue de
    l'émission, à l'échantillon près.

  Code neuf derrière `freeHours.Count > 0` (`LoadAfterFreeHourAsync`) et `hour.IsFree` (une ligne, `StripFreeHourTimes`, dans le chemin ordinaire) :
  le bloc de reprise à froid, `SchedulingMapping`, `Playlist.InsertHour`, `LoadHourAsync`, `Radio.Automation` et `Radio.Audio` ne changent pas.
  L'heure de reprise des notes et de l'incident est arrondie à la seconde la plus proche.
- **« Régénérer la suite »** refuse une heure libre (elle passe telle quelle) et l'heure qui suit une heure libre encore à l'antenne (sa suite
  remettrait son top, qui couperait l'émission).
- **Retirer un écran d'une heure** (pour toutes les heures planifiées, pas seulement libres ; complément ADR-0026 du même jour) :
  `SchedulingService.RemoveScreenFromHourAsync`, `DELETE S/log/hours/{hour}/screens/{listId}` : l'heure de l'écran est vidée **dans sa liste** ;
  le reste suit par le code existant. Vider seulement les copies de l'heure principale ne suffit pas : `ApplyIntegrationAsync` rend l'écran à son
  événement, qui le réinsère, et une copie partielle est refaite au prochain recalcul.
- **Secours et redémarrage** : l'heure chargée à H:45 est persistée telle que transformée (`PlaylistEntries.Timing`) ; le flux de secours (même
  ancienne image) et `ResumeAfterRestart` rejouent la même chronologie. Un redémarrage pendant le débordement reprend l'émission à sa position :
  aucune heure fixe n'est tombée pendant l'arrêt.

**Règle exacte au chargement de l'heure suivante, et écart au plan.** Le plan appliquait la règle dès qu'une heure libre était à l'antenne ou en
attente, et calait Y dès que `resumeAt > Y:00`. Avec un horizon long ou « Charger l'heure suivante » pendant l'heure libre, l'heure d'après (Y+1)
voyait encore l'heure libre dans la playlist : une heure Y calée qui déborde un peu (reprise sur une ligne commencée plus tôt, rattrapée seulement par
une heure fixe) aurait fait caler Y+1 à son tour, sans son top, alors qu'au chargement ordinaire (Y:45, heure libre finie) elle le garde. La règle
retenue demande en plus que **la dernière ligne d'une heure libre placée avant Y finisse après Y:00** ; ainsi seule l'heure que l'heure libre
déborde (ou les heures qu'elle couvre) est calée, et une heure ordinaire suit exactement le chemin d'avant dans tous les autres cas.

**Projection, limites de la tranche 1.**
- Projection qui change après le chargement (pause du moteur, ligne retouchée ou ajoutée, extraits à venir plus courts ou plus longs que leur durée
  nominale, commandes) : fin plus tardive, la reprise vient plus tard, sans coupure ni silence (seule une heure fixe interne de Y peut couper si le
  retard dépasse l'écart jusqu'à elle) ; fin plus tôt, la reprise vient en avance et le prochain repère fixe recale. Garde de recalage : tranche 2.
- La ligne de reprise part du début de son fichier : l'heure Y a le retard de cette ligne jusqu'au prochain repère fixe (une heure fixe peut la
  couper de ce retard, les repères souples ne rattrapent pas).
- Un événement à heure fixe pendant l'heure libre (écran de :15 inséré par son événement, par exemple) coupe comme aujourd'hui ; un écran de
  l'heure suivante inséré par son événement pendant le débordement passe après l'émission. Le geste « Retirer l'écran de cette heure » sert à cela.
- Serveur arrêté avant H:45 et encore arrêté au top : le flux de secours charge l'heure suivante avec l'ancienne règle (il ne connaît pas l'heure libre).
- Une génération qui écrase l'heure libre (« Régénérer l'heure », génération sur une période sans « garder les heures modifiées à la main ») la rend
  ordinaire : protection en tranche 2.
- Déploiement : serveur d'abord (migration), puis l'image du flux de secours (`secours.image.tag`).

**Écartés.** Top souple (pas de bouche-trou devant, l'heure suivante partirait sur son top en retard) ; top fixe déplacé à la fin projetée (l'heure
suivante reprendrait sur son top, pas sur ce qu'elle prévoyait à cet instant) ; drapeau « ne pas couper » dans le moteur (toucherait le moteur
partagé et le poste, et ne dirait pas où reprendre).

**Conséquences.** Contrat 1.29 côté serveur et côté poste (`LogHourDto.IsFree`, `FreeHourRequest`, `FreeHourRules`). Serveur : migration `LogHourFree`,
`SetHourFreeAsync`, `RemoveScreenFromHourAsync`, `LogLoader.LoadAfterFreeHourAsync` et `ProjectBeforeHour`, deux refus de « Régénérer la suite »,
deux routes (`OldRoleRoutes`), audits `log.hour.free` et `log.screen.remove`. Tests : `FreeHourAirTests` (moteur réel en temps simulé : cas réel,
émission jamais coupée, reprise à +63:20 ±50 ms sur la ligne prévue à cet instant, aucun bloc muet, top suivant à l'heure ; 58 min, 2 h, deux heures
libres, ligne de reprise à heure fixe, en position 0, sur un emplacement vide, horizon long, « Charger l'heure suivante », « Vider »), qui échouent
avec le chargeur d'avant ; `FreeHourCharacterizationTests` (heure ordinaire : chemin d'avant, identique sur main) ; `FreeHourRestartTests` ;
`FreeHourServiceTests` ; `ScreensInHourServiceTests` ; `ServerActionHostTests` ; `FreeHourApiTests` ; `MariaDbTests` ; `FreeHourRulesTests`.
Poste : bouton « Heure libre », état et bandeau, « Retirer l'écran de cette heure » (poste, même complément).

## Complément 2026-11-11 (relecture) : recalage de l'heure suivante quand la fin de l'heure libre change

**Constat de la relecture indépendante.** La tranche 1 calculait la reprise une seule fois, au chargement de l'heure suivante (H:45). Rejoué sur le
vrai moteur : l'opérateur arrête l'émission à H:50 (PLAY NEXT) ; l'heure suivante, calée sur 21:03:20, part treize minutes en avance, arrive en
avance sur son repère souple de :20 et l'antenne attend **en silence** dix minutes (un repère souple n'a pas de bouche-trou). À l'inverse, un titre
ajouté après H:45 à une heure libre de 58 minutes était coupé par le top, l'heure suivante ayant été chargée avec son top. Les écrans pub que leur
événement insère encore dans l'heure libre n'étaient pas comptés, et la reprise pouvait tomber au milieu d'un écran intégré (fin d'écran sans son
ouverture).

**Décision : une garde de recalage côté serveur** (`LogLoader.RealignAfterFreeHoursAsync`, appelée par la station à chaque passage du chargeur et
après chaque changement de la playlist ; jamais en pause, hors AUTO, ni quand un studio tient l'antenne). Sans heure libre dans la playlist, une
lecture en mémoire et rien d'autre (vrai depuis la deuxième relecture, ci-dessous) : les heures ordinaires ne déclenchent rien. Pour l'heure qui suit une heure libre, déjà chargée :
- **pas encore partie** (précisé par la deuxième relecture, ci-dessous : la garde part de la playlist, pas du log) : recalée sur la fin projetée de
  l'heure libre, dans les deux sens.
  Fin plus tardive : elle devient calée (top et heures imposées passées retirés, lignes sautées en plus), même si elle avait été chargée ordinaire avec
  son top. Fin plus tôt : les lignes sautées reviennent (relues en base, état rendu) pour reprendre à la ligne prévue à la vraie fin, ou à son top à
  l'heure si l'heure libre finit avant (le bouche-trou comble le trou devant le top). Jamais dans les 20 s qui précèdent la reprise (`RealignGuard`,
  reprise actuelle comme voulue) ; jamais pour remettre un top passé ou à moins de 20 s ; rien quand l'heure libre n'est plus à l'antenne (ce qui joue
  avant l'heure n'est plus elle) ; un seul remplacement groupé de la playlist, les lignes gardées restant les mêmes lignes de playlist (une ligne
  préchargée le reste) ; le log suit (états, notes, écrans intégrés) et un incident dit ce qui ne passe plus ou passe de nouveau ;
- **déjà partie plus tôt que prévu** (PLAY NEXT pendant l'émission : le moteur enchaîne tout de suite la ligne qui suivait) : les lignes sautées et
  prévues à partir de la vraie fin reviennent juste après la ligne qui joue ; le top à son heure si la vraie fin précède l'heure. La ligne partie en
  avance ne repasse pas.
- **Filet contre le silence** : un repère souple de cette heure que l'antenne atteindrait en avance perd son heure et part à la suite. Rien dans le
  moteur partagé : la garde retire l'heure souple dans la playlist. Une heure fixe interne garde son heure (le bouche-trou comble le trou devant elle).

**Autres corrections de la relecture.**
- La projection de fin compte les écrans que leur événement insérera encore dans l'heure libre (`SchedulingService.ScreensToComeAsync`, même placement
  que la durée de l'heure : après la ligne qui joue, ou après la suivante) ; une ligne hors log qui suit l'heure libre (ajout à la main, écran inséré)
  la prolonge ; la projection s'arrête à la première ligne de l'heure suivante.
- `FreeHourRules.ResumeIndex` : la reprise ne coupe jamais un écran intégré ; s'il tombe dans un écran, l'écran repasse en entier depuis son ouverture.
  Même règle au bandeau du poste.
- Une ligne hors log à heure fixe entre le début de l'heure suivante et la reprise perd son heure : elle passe à la reprise au lieu de couper l'heure libre.
- « Vider » : les lignes sautées à cause de l'heure libre sont rendues sans leur note ; un retour par le chemin ordinaire ne garde aucune trace de
  l'heure libre ; un incident n'est jamais écrit deux fois.
- Marquer une heure dont la suivante est déjà chargée (« Charger une heure » en avance) : **refusé**, plutôt que recaler une heure que l'opérateur a
  placée lui-même ; la phrase dit de retirer d'abord l'heure suivante de la playlist.
- Retrait d'un écran d'une heure chargée : refus avec une phrase juste selon que l'écran est intégré (ses lignes sont déjà dans la playlist) ou inséré
  par son événement.

**Ce qui est garanti, exactement.** Une heure libre n'est coupée par rien de ce que la programmation a prévu : ni le top ni les heures fixes de l'heure
suivante, ni ses propres heures fixes internes (retirées). L'heure suivante reprend à la fin réelle de l'heure libre, sur la ligne prévue à cet
instant, tant que la fin change au moins 20 s avant la reprise ; un arrêt plus brusque (PLAY NEXT, retrait dans les 20 dernières secondes) fait partir
la ligne qui suivait, puis les lignes prévues à partir de la vraie fin reviennent juste après. Jamais d'attente en silence sur un repère souple après
une heure libre ; devant une heure fixe, le trou est comblé par le bouche-trou comme toujours (un trou de moins de 3 s reste un court silence). Reste
hors garantie : un événement à heure fixe pendant l'heure libre (écran inséré par son événement en position « heure fixe ») la coupe encore ; une
génération qui écrase l'heure la rend ordinaire ; serveur arrêté au moment où la fin change : le flux de secours suit la playlist telle qu'elle était.

**Tests.** `FreeHourRealignAirTests` (vrai moteur en temps simulé, chargeur toutes les 30 s, garde après chaque changement, bouche-trou de la station) :
PLAY NEXT à H:50, ligne de clôture retirée, titre ajouté après H:45 à une heure libre de 58 min, pause de 3 min, écran de :50 inséré par son
événement, reprise dans un écran intégré, heure ordinaire (la garde ne fait rien), nuit du changement d'heure d'automne. Avec le chargeur de la
tranche 1 et une garde vide, 6 des 8 échouent (silence, coupure, reprise décalée) ; l'heure ordinaire et le changement d'heure passaient déjà.
`FreeHourServiceTests` (marquage refusé quand l'heure suivante est chargée), `FreeHourAirTests` (ligne hors log à heure fixe, « Vider » puis retour par
le chemin ordinaire).

## Complément 2026-11-11 (deuxième relecture) : la garde respecte la playlist, la base d'abord, aucun verrou sans heure libre

**Constats.** La garde reconstruisait l'heure suivante d'après son log et remplaçait toutes ses lignes en attente : une ligne retirée par l'opérateur
revenait, une ligne déplacée reprenait sa place du log, un jingle inséré entre deux lignes se retrouvait après elles. Elle modifiait la playlist puis
écrivait la base en avalant l'erreur : un échec laissait la playlist et le log en désaccord (lignes en double au passage suivant). Enfin, elle prenait
le verrou du chargeur à chaque changement de la playlist, même sans heure libre, et l'attendait depuis la boucle de la station.

**Décisions.**
- **La playlist fait foi.** La garde part des lignes de l'heure suivante présentes dans la playlist, dans leur ordre : une ligne du log absente de la
  playlist a été retirée par l'opérateur et ne revient jamais ; une ligne ajoutée à la main (hors log) ou déplacée garde sa place. La garde ne décide
  que de ce qui passe autour de l'instant de reprise : ce qui ne passe pas se compte sur les heures prévues du log (`FreeHourRules.ResumeIndex`, sur
  les lignes présentes et les lignes remettables, dans l'ordre du log ; jamais au milieu d'un écran intégré). Fin plus tardive : les lignes prévues
  avant la reprise sortent de la playlist (état 3, note « non diffusé : heure libre… »). Fin plus tôt : **seules** les lignes que la garde ou le
  chargement ont sautées (état 3 et cette note) reviennent, devant la première ligne présente de l'heure. Heures imposées : celle du log (top compris)
  tant qu'elle n'est pas passée à la reprise ; une heure posée à la main sur une ligne reste la sienne (sauf passée à la reprise) ; puis le filet
  (repère souple atteint en avance, sur l'ordre réel de la playlist, ajouts à la main compris).
- **La base d'abord, la playlist ensuite** (comme le chargement) : le log est écrit (lignes sautées, lignes remises, écrans intégrés), puis la
  playlist est modifiée en une fois si elle n'a pas bougé depuis la lecture (sinon le log est remis comme avant et la garde repasse). Une écriture qui
  échoue ne touche pas à la playlist et l'heure n'est pas réessayée avant 30 s (`RealignRetry`) : jamais d'essai à chaque tour. Même règle pour les
  lignes remises après un départ en avance. Pendant cette attente, seul le filet contre le silence (playlist seule) passe.
- **Aucun verrou sans heure libre.** La présence d'une heure libre se décide en mémoire avant tout verrou : les heures chargées sont connues du
  chargement (une seule lecture pour une heure arrivée autrement, puis en mémoire ; la mémoire se vide avec les heures anciennes ou rendues par
  « Vider »). Sans heure libre connue dans la playlist : rien, ni attente ni requête. Avec une heure libre, le verrou du chargeur n'est jamais attendu
  depuis la boucle de la station : tenu (chargement, geste d'un poste), la garde rend la main (`RealignBusy`) et repasse au tour suivant.
- **AUTO seulement.** La garde ne fait rien en ASSIST, en LIVE, en pause, quand un studio local tient l'antenne, ni sur le flux de secours : l'heure
  suivante reste alors telle qu'elle a été calée (au chargement ou au dernier passage en AUTO), et la garde reprend au retour en AUTO.

**Ce qui se passe, exactement, dans deux cas limites (jugés acceptables).**
- **PLAY NEXT pendant l'émission** : le moteur enchaîne tout de suite la ligne qui suivait dans la playlist, c'est-à-dire la ligne de reprise prévue à
  la fin projetée, et non celle prévue à l'instant réel de l'arrêt. La garde remet alors juste après elle les lignes sautées prévues à partir de la
  vraie fin : l'heure passe donc d'abord la ligne de reprise, puis les lignes qui la précédaient dans le log, puis la suite. Si l'arrêt a lieu avant
  l'heure, le top revient à son heure, le bouche-trou comble le trou. Les lignes prévues avant l'instant réel de l'arrêt ne passent pas.
- **Fin avancée à moins de 20 s de maintenant** (ligne retirée, arrêt de l'émission juste avant sa fin, PLAY NEXT) : la garde ne touche plus à
  l'heure suivante (sa ligne de reprise est préchargée et armée) ; la ligne de reprise part donc en avance sur ce que prévoit le log, puis les lignes
  prévues à partir de la vraie fin reviennent juste après elle, comme pour PLAY NEXT, si elle dure encore au moins 20 s (sinon elles ne passent pas).
  Une fin qui recule (titre ajouté, même quelques secondes avant la fin) éloigne la reprise : la garde recale normalement.

**Tests.** `FreeHourRealignAirTests` (vrai moteur en temps simulé), ajoutés : retrait, déplacement et jingle inséré par l'opérateur dans l'heure
suivante puis recalage après une pause (ordre gardé, ligne retirée jamais remise, seules les lignes sautées par l'heure libre portent sa note) ;
écriture du log en échec avant le départ de l'heure et après un départ en avance (playlist inchangée, un à trois essais en une minute, recalage une
fois la base revenue, aucun doublon) ; sans heure libre, aucune requête ni attente ; verrou tenu par un chargement, la garde rend `RealignBusy` sans
attendre. Les cinq échouent avec la garde de la première relecture.

## Complément 2026-11-12 : bloc muet du rejeu après PLAY NEXT (pipeline de main)

**Constat.** Sur le runner chargé, `Play_next_during_the_show_before_the_hour_never_leaves_silence…` a entendu un silence à 10:53:40.98 (fin de la
ligne de reprise partie à H:50, trou jusqu'au top remis par la garde). Reproduit en local sous charge (4 échecs sur 36, puis 2 sur 42, dont un sur le
top de l'heure d'après, heure ordinaire) : le bouche-trou est demandé à l'heure (30 s avant le trou, `HardPreload`) mais le rejeu reçoit sa réponse
de 16 s à plus d'une minute et demie d'antenne simulée plus tard. Le moteur tire le bouche-trou sur le pool de threads et en reçoit la réponse par sa file de commandes ; le rejeu
avance d'un bloc par pas aussi vite que la machine le permet : un pool de threads saturé coûte quelques centaines de millisecondes réelles, donc des
dizaines de secondes simulées. La garde, elle, est attendue par le rejeu et n'y est pour rien.

**À l'antenne.** Pas de silence : la garde ne remet une heure fixe que si la ligne à l'antenne dure encore au moins 20 s (`RealignGuard`, boucle de la
station toutes les secondes), et le moteur demande le bouche-trou dès que le trou commence dans moins de 30 s : il a au moins une vingtaine de
secondes réelles pour répondre (une lecture en base). Un silence n'existerait que si le tirage du bouche-trou prenait plus que cette marge (base
bloquée), pour la durée qui la dépasse ; c'est l'exposition de tout bouche-trou devant une heure fixe, sans rapport avec l'heure libre (le détecteur
de silence et la reprise de secours restent le filet).

**Correction (tests seulement).** `AirSimulation` attend, après chaque pas du moteur, qu'un bouche-trou demandé ait répondu et que sa réponse soit dans
la file du moteur : elle arrive au pas suivant, quel que soit l'ordonnancement des threads. Aucun changement du moteur partagé. Test ajouté : le même
cas avec un bouche-trou qui répond en 300 ms réelles ; sans l'attente il échoue à chaque fois, exactement comme le pipeline (silence à 10:53:40.98) ;
avec elle, les tests `FreeHour*` passent 56 fois sur 56 en 14 lots parallèles.

## Complément 2026-11-11 : créneau « Condition », un contenu selon le jour et l'heure (« Système de conditionnel »)

**Demande.** Pouvoir dire, à une place de l'horloge : « en semaine de 06:30 à 09:15, ce jingle ; le vendredi soir, un titre de telle catégorie ;
le reste du temps, rien ». Jusqu'ici il fallait une horloge par cas et autant de cases de grille, ou des exceptions de date. La demande précise
que les heures se donnent **à la minute**, et que trois contenus suffisent : un élément précis, un titre tiré dans une catégorie, ou rien.

**Décision : un nouveau type de créneau, `Condition` (9), qui porte une liste ordonnée de cas (contrat 1.30).**
- **Un cas** = des jours de la semaine (7 bits, bit n = `System.DayOfWeek` n, bit 0 dimanche), une plage en minutes du jour (`FromMinute` incluse,
  `ToMinute` exclue, 1440 = minuit en fin de journée) et un contenu : élément fixe, titre tiré dans une source (catégorie, dossier, filtres), ou
  rien. Une seule plage par cas : deux plages font deux cas.
- **Le premier cas qui correspond gagne.** Les chevauchements sont permis ; un cas entièrement couvert par ceux du dessus n'est jamais atteint,
  le serveur l'accepte et le poste le signale (`ClockConditions.Hits`).
- **Le dernier cas est toujours « Sinon »**, sans drapeau : c'est le cas toujours vrai (tous les jours, de 00:00 à minuit), que le serveur ajoute
  avec le contenu « rien » s'il manque. Il y a donc toujours un cas retenu.
- **Le créneau garde sa place, son heure fixe ou souple et son libellé** ; ses autres champs sont vidés à l'enregistrement. 12 cas au plus,
  « Sinon » compris.

**Règle du jugement : la position prévue du créneau dans l'horloge, pas l'heure où il part vraiment.** C'est le point qui engage l'antenne.
- **Instant jugé.** On parcourt l'horloge dans l'ordre ; le dernier point de repère rencontré avant le créneau donne sa position, en
  millisecondes depuis le début de l'heure :
  1. le créneau a une heure fixe ou souple : cette heure ;
  2. sinon, un repère ou un créneau à heure dite le précède : l'heure de celui-ci ;
  3. sinon, un remplissage le précède : sa fin, soit son « jusqu'à », soit, sans borne, le prochain repère ou créneau à heure dite (à défaut la
     fin de l'heure, ou la durée cible d'un écran) **moins 1 ms** : le créneau appartient encore à ce qui se termine là (un jingle placé après le
     dernier remplissage de l'heure de 07:00 est jugé à 07:59:59,999, pas à 08:00) ;
  4. sinon : 0, le top.

  La durée des éléments ne compte jamais. Un créneau à heure dite reste un point de repère même quand il ne place rien (écran sans campagne, cas
  « rien », écran intégré). L'instant est « début de l'heure en UTC + position », **puis** converti en heure locale de la station : jamais
  « heure locale + position ».
- **Pourquoi pas l'heure réelle de départ.** Elle dépend du tirage (la durée des titres qui précèdent). Le cas dépendrait alors du hasard, et
  surtout le remplissage d'avant réserve le temps du créneau **avant** de tirer ses titres : il réserverait pour un cas et le créneau en placerait
  un autre, d'où une heure trop courte ou trop longue. « Régénérer la suite » d'une heure chargée ne retrouverait pas non plus le même cas. Jugée
  sur la structure, la condition se résout **une fois, avant de dérouler l'heure** ; le générateur déroule ensuite un créneau ordinaire (élément
  fixe ou titre tiré) qui garde l'identifiant, la place et l'heure du créneau Condition. Cible et réserve d'un remplissage, heures fixes,
  reprise : tout lit la même liste résolue (`HourPlan.Slots`), et rien ne change dans ces règles.
- **Limite assumée.** Un créneau **enchaîné** derrière plusieurs titres est jugé à l'heure qui ouvre son bloc, pas à la minute où il passe : après
  un titre de 2 ou de 5 minutes placé au top, il est jugé au top dans les deux cas. Un remplissage plafonné en nombre de titres est jugé comme s'il
  allait jusqu'à sa cible. Pour juger un créneau à sa propre minute, on lui donne une **heure souple** (validé par le demandeur le 2026-11-11) : il
  est alors jugé à cette heure, même s'il part quelques secondes après (un repère souple attend la fin du titre en cours). Le poste affiche la
  position jugée de chaque créneau (« jugé à +30:00 ») et prévient quand le départ estimé s'en écarte au point de changer de cas.
- **Minuit.** Une plage dont la fin précède le début passe minuit et **appartient au jour où elle commence** : « vendredi 23:00–02:00 » vaut le
  vendredi à partir de 23:00 et le samedi avant 02:00 ; elle ne vaut pas le vendredi à 01:00. Une fin saisie « 00:00 » est enregistrée 1440.
- **Changement d'heure.** Rien de particulier, parce que l'instant jugé est un instant réel converti : la nuit d'octobre, l'heure de 02:00 passe
  deux fois et le même cas est retenu deux fois ; la nuit de mars, aucune heure ne porte 02:00–03:00 et aucun instant n'y est jugé. Une horloge
  posée par une exception de date est jugée de la même façon, sur l'heure réelle.

**Ce que fait le générateur.**
- **Cas avec contenu** : le créneau se comporte exactement comme un créneau Élément fixe ou Titre tiré à la même place (même tirage à graine
  égale, vérifié par test). La ligne produite porte le libellé du cas, à défaut celui du créneau.
- **Cas « rien »** : aucune ligne, aucun conflit. À heure dite, la règle est celle de l'écran pub sans campagne : le créneau reste la cible du
  remplissage qui le précède (le bloc garde sa structure) et **ne pose aucune heure** sur l'élément suivant, jamais de repère orphelin qui
  couperait un titre au milieu de l'heure.
- **Jamais de condition muette.** Un créneau Condition sans aucun cas en base, sans « Sinon » quand aucun cas ne correspond, ou dont le cas retenu
  a un contenu illisible (titre tiré sans source : il tirerait dans toute la médiathèque) n'invente rien : il ne place rien et l'écrit en
  **erreur** dans l'heure (« Le créneau « Flash » (condition) n'a aucun cas : rien n'a été programmé pour ce créneau. »). Les cas sont chargés avec
  leur créneau par le modèle (`AutoInclude`) : aucun chemin de lecture ne peut les oublier, ce que des tests prouvent pour la génération, la
  simulation, « Régénérer la suite » et la lecture des horloges.
- **Conflits du contenu** : ce sont ceux des créneaux ordinaires (élément indisponible, fichier manquant, source vide, aucun titre possible, règle
  assouplie), avec dans le détail le cas d'où ils viennent et l'instant jugé (« condition : cas 1 (lun–ven 06:30–09:15), jugée lun. 21/09 à
  07:00:00 (à +00:00 de l'heure) »).
- **« Régénérer la suite »** : ce que l'horloge « place à coup sûr » se lit sur la liste résolue de l'heure. Un flash venu d'un cas, pas encore
  diffusé, est replacé par son créneau quel que soit le point de reprise ; s'il ne retrouve pas sa place avant la ligne gardée qui arrête la
  suite, il est « manquant » (second tirage, puis refus qui nomme cette ligne), jamais « plus prévu par l'horloge ».
- **« Remplacer » une ligne** venue d'un cas « titre tiré » : nouveau tirage dans la source de ce cas, filtres compris, tant que l'horloge n'a pas
  été enregistrée depuis la génération (ses créneaux sont recréés à chaque enregistrement) ; sinon dans la catégorie de la ligne, comme avant.
- **Non touchés** : le bouche-trou et le secours (`AirFillService` ne lit que les créneaux Titre, Remplissage et Séquence), le moteur, l'automation.

**Un seul code de décision.** `ClockConditions`, dans `Radio.Contracts`, porte la règle entière : `JudgedOffsetsMs` (position jugée), `LocalAt`
(conversion), `Covers` / `Match` (cas retenu), `Resolve` (jugement d'une heure), `Effective` (créneau effectif), `Hits` (heures de la semaine
prises par chaque cas), `Normalize` et `Problem` (forme enregistrée, refus en mots d'opérateur), `Describe` (« lun–ven 06:30–09:15 »). Le serveur
l'appelle pour générer et pour valider ; le poste pour l'éditeur et l'aperçu. Les deux ne peuvent pas diverger.

**Stockage.** Table fille `ClockSlotBranches` (migration `20261112140902_ClockSlotBranches`, création de table seule, clé étrangère en cascade
vers `ClockSlots` ; pendant SQLite dans `InitializeSchemaAsync`). Une table et non du JSON parce que cinq contrôles de référence sont des requêtes
sur ces colonnes et voient désormais ce qu'un cas cite : suppression d'un média (élément fixe d'un cas), d'une catégorie, d'un dossier virtuel
(source d'un cas), purge des voice tracks, question posée avant un déplacement qui viderait la source d'un cas. Pas d'identifiant de cas dans le
contrat : les créneaux, donc leurs cas, sont recréés à chaque enregistrement de l'horloge.

**Compatibilité (contrat 1.30).**
- **Poste de moins de 1.30 face à ce serveur.** Il lit l'horloge (le créneau lui arrive avec la nature 9, sans qu'il lise les cas) et la
  renverrait sans les cas, ou sans le créneau. Deux gardes : `Validate` refuse (**400**) un créneau Condition sans cas ou invalide ;
  `SaveClockAsync` refuse (**409**, « Cette horloge contient un créneau « Condition » que ce poste ne sait pas enregistrer… », rien n'est écrit)
  l'enregistrement, par un appelant qui annonce moins de 1.30, d'une horloge qui contient un créneau Condition en base **ou** dans l'envoi
  (duplication comprise). Tout le reste marche pour ce poste : les autres horloges, la grille, la génération, le LOG (les lignes produites sont
  ordinaires), la suppression de l'horloge.
- **Poste 1.30 face à un serveur plus ancien.** Ce serveur accepterait la nature 9, perdrait les cas et ignorerait le créneau sans rien dire : le
  poste ne propose pas la nature (`ClockConditions.TooOldServer`) et relit l'horloge après l'avoir enregistrée.
- **Retour arrière du serveur.** La table reste en base, mais une image d'avant 1.30 ignore les créneaux Condition **sans rien dire** (aucune
  ligne, aucun conflit) : ne pas revenir en arrière tant que des horloges en contiennent, ou les retirer d'abord.

**Écarté pour cette version.**
- Un masque de 168 heures par cas (le format d'ADR-0028) : il ne sait pas dire « 06:30 », la demande est à la minute.
- D'autres contenus dans un cas : bloc de séquence ou remplissage (la couleur musicale par heure est déjà la séquence de la case de grille),
  écran, spots, voice track, extraits, repère, condition dans une condition.
- Des dates dans une condition : une date précise passe par une exception de date de la grille.
- Une condition sur chaque créneau ordinaire, ou des cas rangés comme des créneaux enfants dans `ClockSlots`.
- Juger au départ réel du créneau (voir plus haut).

**Laissé tel quel, à savoir.** La ré-importation mAirList **remplace** les horloges qu'elle écrit, c'est son contrat : une horloge de même
code perd ses créneaux Condition. L'import mAirList ne produit pas de créneau Condition.

**Conséquences.** Contrat 1.30 côté serveur et côté poste (écrit d'abord en 1.29 ; l'heure libre, fusionnée avant, a pris 1.29) (`ClockSlotKind.Condition`, `ClockSlotDto.Branches`, `ClockSlotBranchDto`, `JudgedCondition`,
`ClockConditions`). Serveur : entité `ClockSlotBranch`, migration, `SchedulingMapping` (cas à l'aller et au retour), `SchedulingService`
(`Validate`, garde de contrat de `SaveClockAsync`, liste résolue pour « Régénérer la suite », source du cas pour « Remplacer »),
`LogGenerator.ResolveConditions` et `HourPlan.Slots`, les cinq contrôles de référence, la suppression d'une station, `program clocks`.
Tests : `ClockConditionsTests` (règle, le même fichier côté serveur et côté poste), `LogGeneratorConditionTests`, `ClockConditionServiceTests`,
`ClockConditionGenerationTests`, `ClockConditionReferenceTests`, `ClockConditionApiTests`, rejeu sur le vrai moteur dans
`AirTimeSimulationTests`, un test MariaDB. **Déploiement avec migration** : la table se crée au démarrage du nouveau serveur, sans reprise de données.

## Complément 2026-11-12 (relecture) : créneau « Condition », liste principale seulement ; gardes sous verrou

**Constat.** Relecture indépendante. Une condition posée dans l'horloge d'un écran (liste séparée) était jugée au
**début** de l'heure (`ResolveConditions` partait de `HourStartUtc`), alors que l'heure d'un écran passe à la minute d'insertion de sa liste
(événement `InsertList`, minute connue seulement de l'événement) : un écran de 09:45 avec un cas « 09:00–09:30 » jouait ce cas. La garde de
contrat (« l'horloge en base contient-elle une condition ? ») était une lecture faite hors de la transaction de l'écriture.

**Décision.**
- **Liste principale seulement**, comme le voice track. `Validate` refuse (**400**) un créneau Condition dans une horloge d'écran, avec la phrase
  du contrat `ClockConditions.MainListOnly` (« Une condition se pose dans l'horloge de la liste principale, pas dans celle d'un écran : l'écran
  passe à sa minute d'insertion, et la condition y serait jugée au début de l'heure. ») suivie du numéro du créneau ; `ClockConditions.ListProblem`
  la rend au poste avant l'envoi. Une base qui contient déjà ce cas n'est jamais muette : à la génération d'une heure d'écran, le créneau ne joue
  rien et un conflit en erreur le dit (même phrase, « Rien n'a été programmé pour ce créneau. », conseil de le retirer de l'horloge de l'écran).
  Le contrat ne change pas (1.30) : le refus porte sur une combinaison que ce serveur n'a jamais générée correctement. Une horloge d'écran déjà en
  base avec une condition ne se corrige que depuis un poste 1.30 (retirer le créneau, puis enregistrer) : un poste 1.29 reçoit 409 (`TooOldPoste`)
  même s'il retire le créneau, puisque l'horloge en base en contient un. Elle se supprime de partout (poste de toute version, API).
- **Gardes sous verrou.** `SaveClockAsync` lit l'horloge en base sous le verrou de sa ligne, dans la transaction de l'écriture, avant de la lire
  pour l'écrire (`StoredConditionAsync` : MariaDB `FOR UPDATE` puis créneaux `LOCK IN SHARE MODE` ; SQLite : écriture neutre qui prend le
  verrou de la base), pour l'appelant de moins de 1.30. Un poste qui pose une condition sur la même
  horloge au même moment fait attendre l'appelant plus ancien, qui la voit puis est refusé. (Correction de la deuxième relecture :
  dans l'ordre écrit ici, l'inverse n'attendait pas, il y avait interblocage ; voir le complément suivant.)
- **`program clocks`** : `JudgedOffsetsMs` y suppose une heure de 60 min ; c'est la durée de la liste principale (la seule qui porte une
  condition désormais), la position affichée est celle de la génération.

**Tests.** `LogGeneratorConditionTests` (condition dans l'horloge d'un écran : rien n'est joué, conflit en erreur ; échouait avant : le cas de
09:00 était joué dans l'écran de 09:45), `ClockConditionApiTests` (refus 400 du PUT, création et modification, la même horloge passe dans la liste
principale), `MariaDbTests` (réécriture par un appelant ancien pendant qu'un poste pose une condition sans avoir validé : elle attend, puis est
refusée ; échouait avec l'ancienne vérification hors transaction).

## Complément 2026-11-12 (deuxième relecture) : un seul ordre de verrous pour enregistrer une horloge

**Constat.** Sur MariaDB, le lot d'enregistrement d'un poste efface les créneaux de l'horloge puis met à jour sa ligne ; la garde du complément
précédent prenait la ligne (`FOR UPDATE`) puis lisait les créneaux (`LOCK IN SHARE MODE`), dans l'ordre inverse. Deux appelants
qui enregistraient la même horloge au même moment pouvaient s'interbloquer : MariaDB annulait l'un d'eux (erreur 1213, en 32 ms dans la sonde du
relecteur), la stratégie de reprise rejouait son lot, qui refusait alors comme il faut. Aucun écrasement, mais un interblocage au journal et un
lot rejoué. La phrase « l'inverse attend aussi » du complément précédent était fausse.

**Décision.** `SaveClockAsync` prend, pour **tout** appelant (poste à jour compris), la ligne de l'horloge existante (`FOR UPDATE`, par sa clé)
juste après le verrou des séquences citées, avant toute lecture de l'horloge et avant son lot d'écriture ; la garde lit ensuite les créneaux sous
cette ligne. Deux enregistrements de la même horloge se suivent sur cette ligne, le second lit l'état validé ; aucun ne prend les créneaux avant la
ligne, il n'y a plus de cycle entre deux enregistrements d'une même horloge. L'horloge est repérée par son numéro avant la transaction
(`ExistingClockIdAsync`) : la ligne est prise par sa clé primaire, sans verrou d'intervalle sur la table des horloges, et aucune lecture ordinaire ne fige
l'instantané de la transaction avant le verrou. Une horloge nouvelle n'a rien à verrouiller ; si elle apparaît entre le repérage et la transaction,
la garde la lit après le chargement. Coût : une requête de repérage et une ligne verrouillée par enregistrement d'horloge sur MariaDB. SQLite
inchangé (écriture neutre pour les seules gardes, la base n'a qu'un écrivain). (Correction de la troisième relecture : la suppression d'une
liste d'écran prenait bien la ligne des horloges après leurs créneaux, d'où un cycle ; voir le complément suivant, qui énumère les écritures
couvertes.)

**Tests.** `ClockLockMariaDbTests` : un poste à jour arrêté juste avant son lot (créneaux effacés, ligne mise à jour), un second appelant, plus ancien, qui demande
la ligne, puis le poste relâché : le second attend, est refusé, la condition du poste reste, aucune commande en échec et la ligne n'est demandée qu'une
fois (pas de lot rejoué). Échouait avant le correctif : ligne demandée deux fois (lot rejoué après l'interblocage). Le test MariaDB du complément
précédent (poste en SQL brut, aucun écrasement) passe toujours.

## Complément 2026-11-12 (troisième relecture) : la suppression d'une liste d'écran et d'une station prennent les horloges d'abord

**Constat.** `DeleteListAsync` (suppression d'une liste d'écran) efface des créneaux de toutes les horloges de la station, puis ramène leur liste
à la principale (`UPDATE Clocks`). Un enregistrement d'horloge tient déjà la ligne de son horloge avant son lot : les deux ordres se croisaient,
MariaDB annulait l'un (13 ms dans la sonde du relecteur) et l'enregistrement était rejoué. La phrase du complément précédent, « pas de cycle avec
eux », était fausse.

**Décision.** Sur MariaDB, une écriture qui touche les créneaux ou les lignes de plusieurs horloges prend d'abord les lignes `Clocks` de la station,
`FOR UPDATE` par leur clé, dans l'ordre des numéros (`SchedulingService.LockStationClocksAsync` : numéros lus, puis lignes prises par la clé
primaire, sans verrou d'intervalle sur la table des horloges). Règle commune, suivie par les écritures ci-dessous : **séquences, puis lignes
des horloges, puis créneaux et cas**. Écritures couvertes :
- `SaveClockAsync`, tous ses appelants (poste par `PUT S/clocks`, import mAirList, conversion des
  écrans, programmation par défaut) : séquences citées, ligne de l'horloge existante, puis créneaux effacés et réécrits, ligne mise à jour ;
- `DeleteListAsync` : lignes de toutes les horloges de la station (ordre des numéros), puis lignes de log, créneaux Écran de la liste, grille,
  heures de la liste, liste des horloges ramenée à la principale ;
- suppression d'une station (`StationAdminService.DeleteAsync`) : séquences de la station (ordre des numéros, comme `LockTemplatesAsync`), puis
  lignes de ses horloges, au début de la transaction ; ensuite cas, créneaux, horloges, séquences ;
- `DeleteClockAsync` : supprime la ligne de l'horloge, créneaux et cas partent par la cascade de la base (ligne puis enfants) ;
- `DeleteTemplateAsync` : prend la séquence, puis lit créneaux et horloges en partage, sans prendre une ligne d'horloge en exclusif.
Aucune autre écriture ne modifie les tables `Clocks`, `ClockSlots` ou `ClockSlotBranches` (les contrôles de référence lisent, ou refusent).
SQLite inchangé : la base n'a qu'un écrivain.

**Cas résiduels, connus et laissés (quatrième relecture).** La règle ne supprime pas tout interblocage. Un cas rare reste, entre une opération
d'administration exceptionnelle et une écriture d'horloge :
- une horloge **nouvelle** enregistrée pendant `DeleteListAsync` : sa ligne n'existe pas encore au moment où la suppression verrouille les
  horloges de la station ; l'effacement des créneaux Écran par la suppression pose un verrou d'intervalle sur `ClockSlots`, que l'insertion des
  créneaux de la nouvelle horloge attend, pendant que la mise à jour `UPDATE Clocks … WHERE StationId …` de la suppression attend la ligne non
  encore validée de cette horloge ;
Dans ce cas MariaDB détecte l'interblocage et annule l'une des deux transactions, `EnableRetryOnFailure` la rejoue en entier, et l'état final
est correct : rien n'est écrasé ni perdu. Décision : ne pas étendre les verrous pour eux (chaque verrou de plus touche toutes les écritures
d'horloge) ; un interblocage au journal dans ces circonstances est attendu.

**Tests.** `ClockLockMariaDbTests` : un enregistrement d'horloge arrêté juste avant son lot (ligne prise), la suppression d'une liste d'écran
lancée en même temps attend, puis les deux aboutissent ; aucune commande en échec, la ligne de l'horloge demandée une fois par l'enregistrement et
la liste supprimée une fois (aucun rejeu). Échouait avant le correctif : « … to be 1 because l'enregistrement n'est pas rejoué, but found 2 ».

## Complément 2026-11-17 : édition d'une heure prise dans une transaction

Toute édition d'une heure planifiée (`EditAsync` : remplacer, retirer, insérer, déplacer, importer, heure libre, retrait d'un écran) prend
l'heure par une mise à jour conditionnelle dans une transaction, `UPDATE LogHours SET Version = Version + 1 WHERE Id = @id AND State IN (0, 2)`,
avant de la lire et de l'écrire ; l'édition d'une heure d'écran intégrée prend aussi l'heure principale et y recopie l'écran dans le même commit.
Détails, refus et limites : ADR-0026, complément du même jour.

## Complément 2026-11-17 : heure libre, suite (heure déjà chargée, flux de secours, événements à heure fixe)

**Constat.** Après la tranche 1 et ses relectures, trois cas restaient hors garantie : une heure ne se marquait plus une fois chargée (vers H:45), même
longtemps avant son top ; le flux de secours chargeait l'heure suivante avec son top en heure fixe (« il ne connaît pas l'heure libre ») ; un événement à
heure fixe (écran pub « à heure fixe », PlayNext d'une liste d'actions) coupait encore l'heure libre.

**Décision 1 : marquer (ou démarquer) une heure déjà chargée, tant qu'elle n'a pas commencé (contrat 1.31).** Même route (`PUT S/log/hours/{hour}/free`).
`SchedulingService.SetHourFreeAsync` lève `LoadedHourFreeException` sur une heure chargée ; l'API passe alors la main à la station qui tient la playlist dans
ce processus (`StationRuntime.SetLoadedHourFree` puis `LogLoader.SetLoadedHourFreeAsync`, sous le verrou du chargeur, fichier `LogLoaderFreeHourOnAir.cs`) ;
sans elle, le 409 d'avant.
- **Commencée** = une de ses lignes est partie, à l'antenne ou sautée ; une de ses lignes est engagée par le moteur (`AutomationEngine.IsCommitted`, contexte
  d'édition des gestes du direct) ; ou sa première ligne part dans moins de 20 s (`FreeHourOnAirRules.ImminentGuard`, la garde de
  `PlaylistEditRules`), départ projeté comme pour la reprise (une heure chargée « en suivant » part avant son heure). Refus aussi : plus aucune ligne à
  venir, heure suivante déjà chargée (comme pour une heure planifiée : on ne recale pas une heure que l'opérateur a placée lui-même), studio local qui tient
  l'antenne, heure passée.
- **Règle** : sur ses lignes en attente, toute heure fixe ou souple est retirée, sauf celle de sa première ligne du log (son top). Rien de ce qui joue n'est à
  elle, rien d'engagé n'est touché (refus). Le log suit : marque, heures des lignes 1 et plus, durée projetée de la playlist (`ProjectHour`, écrans à venir
  compris) et son information « Heure libre : elle dure… », version, auteur, note « Passée en heure libre une fois chargée… ». **La base d'abord, la playlist
  ensuite**, en une fois, si les lignes de l'heure n'ont pas bougé (ni départ, ni ordre, ni ligne engagée entre-temps) ; sinon la base est remise comme avant
  et le refus le dit (même atomicité que « Régénérer la suite »). Démarquer ne remet pas les heures retirées (comme pour une heure planifiée).
- **Recalage** : la marque est posée dans la mémoire de la garde (`_freeKnown`) ; l'heure suivante, chargée ensuite (H:45), reprend calée sur la fin
  (`LoadAfterFreeHourAsync` relit la marque en base) et la garde la suit comme une heure marquée au planning. L'heure qui suit une heure libre encore à
  l'antenne, déjà calée (pendant le débordement), peut être marquée à son tour tant que sa ligne de reprise n'est pas partie : la garde remet ses lignes
  sautées, sans heure imposée, et elle passe en entier à la suite (comme deux heures libres de suite).

**Décision 2 : le flux de secours suit la même règle.** Le secours lit les heures libres récentes ou à venir (`SecoursPlan.FreeHours`, depuis H-4, une
requête de plus toutes les 30 s) et marque les heures du log qu'il charge (`SecoursLogHour.IsFree`, heures fixes internes retirées comme au chargement). Sa
playlist (`SecoursPlaylist`) applique la règle du chargeur sans base (`LogLoader.ApplyFreeHoursOffline`) à la prise d'antenne, puis aux seules heures ajoutées
en cours de coupure : même projection (`ProjectBeforeHour`, sans les écrans que leur événement insérerait : le secours n'exécute aucune action), même
`ResumeIndex` (jamais au milieu d'un écran, les lignes d'un écran reconnues à son nom), même retrait des heures imposées passées, même filet (repère souple
atteint en avance), mêmes lignes hors log qui passent à la reprise. Une heure déjà calée par le serveur reste comme elle est (même projection, rien à
retirer) ; une heure déjà partie, ou déjà dans la playlist du secours, n'est jamais recalée (le secours ne recale rien, comme le serveur hors AUTO). Une heure
entièrement couverte est retirée et la relecture suivante du log ne la remet pas. Rien n'est écrit en base (le secours n'écrit jamais). Sans heure libre :
exactement le chemin d'avant. Limite levée de la tranche 1 : « serveur arrêté avant H:45 : le secours charge l'heure suivante avec l'ancienne règle ».

**Décision 3 : un événement à heure fixe ne coupe jamais une heure libre.** Choix : **décaler les insertions, sauter les coupures, et le dire.** Les actions
d'un événement **tiré à son heure** (`ActionEngine.EventFired` : le flot de l'événement est marqué par un `AsyncLocal`) passent par `FreeHourEventHost`, que
`StationActionsRunner` pose devant l'hôte du serveur. Pendant qu'une heure libre est à l'antenne (la ligne qui joue est d'une heure libre, ou hors log à la
suite d'une heure libre : écran inséré, ajout à la main ; `LogLoader.FreeHourOnAirAsync`, en mémoire dans le cas courant ; jamais pendant un bouche-trou, qui comble le trou après une heure libre finie) :
- **insertion à heure fixe** (`InsertList` d'un écran « à heure fixe », `InsertMedia`, `InsertFromSource`, `InsertHook` avec `timing=Hard`) : insérée à sa
  position **sans heure fixe** ; elle passe après la ligne à l'antenne, comme un écran « après la ligne » (une position « fin » devient « après la ligne à
  l'antenne », relecture ci-dessous). Pendant le débordement, quand l'heure libre finit sur une émission d'un seul fichier, la ligne à l'antenne est cette
  émission : l'écran passe donc à la reprise. Si d'autres lignes de l'heure libre la suivent (titre de clôture, jingle) ou si une ligne a été ajoutée à la
  main après sa fin, l'écran passe après la ligne qui joue, avant ces lignes : la fin de l'heure libre recule d'autant. Dans tous les cas, la garde le compte
  dans la fin de l'heure libre (l'heure suivante reprend après lui). Pendant l'heure libre elle-même, il passe au plus près de son heure sans rien couper,
  comme les écrans « après la ligne » de l'heure libre (déjà comptés) ;
- **PlayNext, Fade, Stop, SkipNext, Resume** : **sautées** (elles couperaient ou sauteraient une ligne de l'heure libre) ;
- le reste passe tel quel : insertions sans heure fixe ou souples (elles ne coupent rien), `SetMode` (un passage en direct est voulu), `Log`, cartouches.

Chaque adaptation est écrite en incident `programmation` : « Événement « Écran PUB15 » de 20:15 pendant l'heure libre de 20 h : l'écran « PUB15 » passe sans
heure fixe, à sa place dans la playlist (après la ligne à l'antenne) : il ne coupe pas l'heure libre. », « … : « PlayNext » n'est pas exécuté : il couperait
l'heure libre, qui passe en entier. ». Pourquoi décaler plutôt que sauter un écran : un spot vendu passe (le relevé le compte) et l'heure suivante en tient
compte ; un écran qui ne doit pas passer se retire de l'heure (« Retirer l'écran de cette heure »). Pourquoi pas « à la reprise » au sens strict (devant la
première ligne de l'heure suivante) : pendant l'heure libre, cela renverrait un écran de :15 à la fin de l'émission ; « après la ligne à l'antenne » donne la
reprise pendant le débordement et l'instant le plus proche pendant l'heure libre, avec une seule règle. Ce qui n'est pas touché : un bouton, un raccourci,
le GPIO, l'API (« tirer maintenant ») et les lignes Commande de la playlist sont des gestes voulus et passent tels quels ; le flux de secours n'exécute aucune
action. Une lecture qui échoue laisse l'action passer comme avant. Rien dans le moteur d'actions partagé (`Radio.Automation`).

**Ce qui est garanti, exactement.** Rien de ce que la programmation, ses événements à heure fixe ou le flux de secours ont prévu ne coupe une heure libre ;
l'heure suivante reprend à sa fin, sur la ligne prévue à cet instant, sur le serveur comme sur le secours. Reste hors garantie : un geste d'opérateur (PLAY
NEXT, bouton qui coupe) ; une ligne hors log à heure fixe posée à la main dans l'heure libre elle-même (la garde et le secours ne retirent l'heure d'une
telle ligne qu'entre le début de l'heure suivante et la reprise).

**Tests.** `FreeHourOnAirTests` (vrai moteur en temps simulé, chargeur et garde comme la station) : heure chargée marquée à H-12 min (cas réel, heure fixe
interne retirée, reprise à +63:20 ±100 ms, aucun silence) ; redémarrage pendant le débordement après ce marquage (l'émission reprend, la reprise suit) ;
refus (moins de 20 s, commencée, ligne engagée, heure suivante chargée : ni la base ni la playlist ne changent) ; heure suivante marquée pendant le
débordement (elle passe en entier à la suite) ; trois événements tirés à leur heure (fondu à :30, écran « à heure fixe » à :50, jingle à heure fixe à :01
pendant le débordement) : rien de coupé, écran après l'émission, reprise après l'écran et le jingle ; heure ordinaire : les mêmes événements coupent comme
avant. `FreeHourSecoursTests` (secours repris comme en vrai, sans bouche-trou) : prise de main à H:30 (heure suivante pas chargée), à H:50 (calée par le
serveur), à P:40 (heure libre pas encore chargée) ; sans heure libre, le top coupe comme avant. `FreeHourEventHostTests` (vrai moteur d'actions : bouton et
« tirer maintenant » intacts, aucune question sans action qui coupe, lecture en échec), `ServerActionHostTests` (assemblage de la station),
`FreeHourOnAirApiTests` (route, station dans le processus, audit). Sans le correctif : le marquage d'une heure chargée était refusé ; sur le secours, les cas
H:30 et P:40 coupent l'émission au top ; sans la garde des événements, le fondu de :30 coupe l'émission.

## Complément 2026-11-17 (relecture) : heure libre à moitié appliquée, lecture périmée, position « fin », question bornée

**Constats de la relecture indépendante.**
- Le marquage d'une heure chargée écrit la base, puis la playlist, dont l'écriture en base est différée. Un redémarrage entre les deux, ou une remise en
  état de la base qui échoue après un refus, laisse la base « libre » et la playlist avec ses heures imposées. Un nouvel essai répondait « déjà libre » sans
  rien appliquer.
- `KnownFreeAsync` lit la marque hors verrou, puis l'écrivait en mémoire : une lecture faite avant un marquage pouvait effacer ce marquage.
- Un écran inséré par son événement à heure fixe en position « fin » se rangeait, sans heure fixe, derrière l'heure suivante déjà chargée : il passait très
  tard, ou ses spots étaient sautés à un top.
- La question « heure libre à l'antenne ? » des événements pouvait attendre une lecture en base sans limite, sur le fil des actions.

**Décisions.**
- **Réparation, idempotente** (`LogLoader.RepairFreeHourTimes`). Sur une heure chargée libre en base, toute heure fixe ou souple encore posée sur ses lignes
  en attente est retirée, sauf son top tant qu'elle n'a pas commencé. Jamais sur une ligne préchargée, engagée par le moteur, ou dont l'heure fixe tombe
  dans moins de 45 s. Deux chemins :
  - un nouvel essai du geste sur une heure déjà libre en base répare au lieu de répondre « rien à faire », et remet la mémoire de la garde à jour ;
  - la garde de recalage répare d'elle-même chaque heure libre active, à chaque passage, en AUTO. C'est le cas d'après un redémarrage, quand le poste
    affiche déjà « Rendre ordinaire » et que l'opérateur ne refait pas le geste.

  Une heure marquée au planning n'a rien à réparer : sans heure imposée, rien ne change.
- **La mémoire de la garde ne recule jamais** : la valeur lue hors verrou n'est ajoutée que si l'heure est encore inconnue (`TryAdd`). Le chargement et le
  marquage restent les seuls à l'écrire.
- **Position « fin »** d'une insertion à heure fixe pendant une heure libre : elle devient « après la ligne à l'antenne », comme les autres positions.
  L'écran passe à la fin de l'heure libre, et la garde le compte dans la reprise.
- **Question bornée** à 1,5 s (`FreeHourEventHost.DefaultLookupTimeout`). Sans réponse dans ce délai, l'action passe telle quelle, comme avant :
  - une heure libre chargée, marquée par un poste ou déjà vue par la garde est toujours connue en mémoire, sans lecture ;
  - seule une heure encore inconnue (arrivée par « Charger une heure » ou après un redémarrage, avant le premier passage de la garde) demande une lecture ;
  - une station sans heure libre doit jouer exactement comme avant.

  Le fil des actions n'attend jamais plus de 1,5 s par action.

**Tests.** Ajoutés à `FreeHourOnAirTests` :
- marquage à moitié appliqué après un redémarrage, réparé par un nouvel essai, ou par la garde seule (vrai moteur, l'émission passe en entier) ;
- remise en état de la base en échec, puis nouvel essai qui applique la règle à la playlist ;
- lecture périmée de la garde pendant un marquage.

Ajoutés à `FreeHourEventHostTests` : position « fin » ; question sans réponse, avec l'action exécutée en moins de 2 s.

Ajouté à `FreeHourSecoursTests` : le serveur revient pendant le débordement après le secours. Il reprend l'émission là où le secours l'a menée, et l'heure
suivante reprend à sa fin.

Les cinq premiers échouent sans le correctif. Le test de la question sans réponse n'a pas été lancé sans le correctif : il n'y aurait jamais fini.

## Complément 2026-11-17 (relecture, passe 2) : le top d'une heure libre reconnu comme au chargement

La réparation reconnaissait le top comme « la première ligne de l'heure dans la playlist, à heure fixe à :00:00 » ; le chargement et le marquage gardent la
ligne de **position 0 du log**, quelle que soit son heure (top à :00:05) ou sa place (ligne déplacée devant lui). La garde retirait donc l'heure fixe du top
d'une heure libre marquée au planning dès H:45 : elle ne partait plus à son heure. Elle reconnaît désormais le top par la position 0 du log
(`LogLoader.TopEntryId`, un emplacement voice track vide en tête passant la main à la ligne suivante, comme au chargement), relu dans le log de chaque
heure libre active. Au démarrage de la station, la marque des heures déjà chargées entre en mémoire en une lecture (`WarmFreeHoursAsync`) : une heure libre
chargée avant un redémarrage est connue tout de suite, en ASSIST aussi, sans lecture au moment d'un événement. Tests : la garde ne change rien avec un top
souple (joué en heure fixe à :00, déjà bien traité), un top à :00:05 et une ligne déplacée devant le top (les deux derniers échouent sans le correctif) ;
mémoire chargée au démarrage (une lecture, aucune au moment d'un événement) ; le test de la question sans réponse a une limite de 10 s.

## Complément 2026-11-17 : retrait groupé de lignes du log

**Constat.** Dans Programmation › LOG, on ne retire qu'une ligne à la fois. Vider la fin d'une heure, ou faire de la place à une émission,
demande autant de gestes (et autant d'écritures, de versions et de notes « modifiée à la main ») que de lignes.

**Décision.** Une route de retrait groupé, `POST S/log/entries/remove` (contrat 1.32), et une règle par ligne partagée par le serveur, le poste
et sa démonstration (`LogBulkRemoval` dans le contrat) :
- chaque ligne demandée est jugée **seule**, dans cet ordre : heure chargée dans la playlist d'antenne, ligne d'un écran pub intégré (elle se
  retire avec l'écran ou dans sa liste), ligne déjà passée ou commencée (heure du serveur, départ prévu au plus tard maintenant), voix enregistrée
  (voice track, emplacement rempli, voix posée pendant la ligne). Une ligne protégée reste, avec sa raison ; **les autres partent**. Un
  emplacement encore vide n'a rien d'enregistré : il part ;
- les lignes qui partent suivent les règles de « Retirer » (`SchedulingService.RemoveLine`, extraite de `RemoveEntryAsync` sans changer son
  comportement) : marqueurs rendus au précédent d'un emplacement rempli, heure fixe reportée sur la ligne suivante si elle n'en a pas. Les lignes
  d'une heure sont retirées dans l'ordre de l'heure : le top d'une ligne retirée avec sa voisine passe à la première ligne qui reste ;
- **une écriture par heure touchée**, par le chemin de toute édition (`EditAsync` : version + 1, auteur, poste, conflits recalculés, écrans
  intégrés suivis) : une heure est retirée en entier ou pas du tout. Une heure dont aucune ligne ne peut partir n'est pas écrite (ni version ni
  note). Une transaction englobant plusieurs heures aurait demandé de réécrire `EditAsync` (contexte de tirage et conflits par heure, intégration
  des écrans après l'écriture) ; la demande admet une transaction par heure si le tout reste cohérent et que chaque refus est dit : c'est le cas, la
  réponse dit heure par heure ce qui est parti et ce qui est resté ;
- les heures se font l'une après l'autre **jusqu'au bout**, même si le poste coupe (seule la lecture initiale suit la requête) : le bilan
  rendu, et l'audit, sont toujours justes. Une heure chargée entre la lecture et l'écriture est refusée en entier, ses lignes reviennent avec la
  raison « heure déjà chargée » ;
- **une seule ligne d'audit** `log.entries.remove` pour la demande : les totaux d'abord (l'audit coupe à 2048 caractères ; le journal du
  serveur garde la ligne entière), puis les lignes retirées heure par heure et les gardées avec leur raison.

**Retrait d'une seule ligne.** Inchangé, par l'ancienne route : il ne refuse ni une ligne passée ni une voix enregistrée (sa confirmation nomme la
ligne). Les deux protections nouvelles ne valent que pour le retrait groupé, où l'opérateur ne relit pas chaque ligne une à une.

**Déplacer plusieurs lignes : non retenu pour l'instant.** `MoveEntryAsync` déplace une ligne en laissant l'heure fixe à sa position et ramène
toute position hors d'un écran intégré. Pour un groupe, il faudrait décider ce que deviennent plusieurs heures fixes, une sélection non contiguë,
une sélection à cheval sur deux heures (une ligne ne change pas d'heure), un dépôt au milieu de la sélection ou d'un écran, et le glisser-déposer
du poste ne porte qu'une ligne. Ce n'est ni simple ni sûr en une route ; à reprendre séparément si le besoin se confirme.

**Compatibilité.** Contrat 1.32 (numéro provisoire, renuméroté à la fusion). Un poste plus ancien retire ligne par ligne. Un poste 1.32 face à
un serveur plus ancien grise le retrait de plusieurs lignes, avec sa raison, et garde le retrait d'une ligne (voir ADR du poste).

**Tests.** `BulkRemovalServiceTests` (deux heures, une écriture chacune, top reporté par-dessus une ligne retirée ; chaque protection et sa
raison, ligne inconnue ; heure non écrite quand rien ne part ; demande vide ou trop grande ; retrait d'une ligne inchangé),
`BulkRemovalApiTests` (vrai Kestrel : réponse, une ligne d'audit, 403 sans le droit, 400 audité), `LogBulkRemovalTests` (règle et phrases).

## Complément 2026-11-17 (relecture) : retrait groupé, une panne au milieu ne coupe plus la demande

**Constat de la relecture.** Seuls les refus (`InvalidOperationException`, `ArgumentException`) étaient classés. Une panne de la base sur la
deuxième heure (verrou, `DbUpdateException`) ou l'écriture concurrente d'un autre poste (`DbUpdateConcurrencyException`) remontait en 500 : la
première heure restait écrite, sans ligne d'audit ni bilan.

**Décision.** Toute exception est rattrapée heure par heure. Les lignes demandées sont relues dans la base, et chacune est classée d'après ce
qu'elle contient vraiment : partie (l'écriture a eu lieu, même si une étape qui suit a échoué), ou gardée. Une heure où rien n'a été écrit est
**rejouée une fois** depuis la base relue (cas d'un autre poste ou d'un verrou passager) ; si elle échoue encore, ses lignes sont gardées avec
« erreur du serveur pendant l'écriture (réessayez) ». Si même la relecture échoue : « erreur du serveur, état incertain (relisez l'heure avant de
réessayer) ». Les autres heures continuent, la réponse est un bilan exact et la ligne d'audit est toujours écrite. Une panne avant toute écriture
(lecture initiale des lignes) est auditée « échec avant toute écriture » avant le 500.

**Confirmation.** « en une seule fois » disparaît (c'est une écriture par heure), et « les lignes suivantes avancent d'autant » devient « les
lignes qui suivent partent plus tôt, jusqu'à la prochaine heure fixe » : une heure fixe dure arrête le recalage.

**Tests.** `BulkRemovalServiceTests` : panne forcée sur la deuxième heure (rejouée une fois, bilan partiel exact, heure intacte) ; écriture
concurrente d'un autre poste puis retrait rejoué (version + 2). `BulkRemovalApiTests` : panne réelle de SQLite (déclencheur sur la ligne de la
deuxième heure), réponse partielle et une ligne d'audit.

## Complément 2026-11-17 (deuxième relecture) : savoir si notre écriture a eu lieu

Après une panne, « la ligne n'est plus en base » ne prouve pas que ce retrait l'a retirée : un autre poste a pu le faire, et alors notre écriture
a échoué (ligne déjà supprimée). Le serveur regarde maintenant l'heure relue : la version, l'auteur et l'instant que cet essai y a posés. Écriture
faite : les lignes absentes sont retirées par nous. Pas d'écriture : l'heure est rejouée une fois (une ligne déjà absente y devient
« introuvable »), puis, au second échec, chaque ligne absente est « introuvable », chaque ligne présente « erreur du serveur (réessayez) ».
Toutes les lignes demandées sont classées, même si la panne arrive avant leur tri (lecture de l'heure, contexte de tirage).
Tests : un autre poste retire X pendant notre retrait de X et Y, sans panne simulée (X introuvable, Y rejouée et retirée) ; panne avant le tri.

## Complément 2026-11-17 : la fin d'un bloc garde l'alternance de la séquence

**Constat.** Une séquence alterne musique et jingle de flux (pop, jingle, rock, jingle, électro, jingle ; jingles de 2 à 4 s). Dans le LOG, la fin
de deux blocs collait deux titres : pop puis rock devant l'écran de :15, pop, électro, pop devant celui de :45. Partout ailleurs, l'alternance
tenait.

**Cause.** `LogGenerator.PickToFit` → `FinishAny` (et l'étape 3, « un élément plus court d'une autre source ») : près de la fin, au tour du jingle,
il cherchait un élément qui finisse dans la fenêtre « dans la source du tour, puis dans les autres sources du bloc ». Un jingle de 3 s ne finit
jamais un reste de 3 minutes ; un titre d'une autre source, si. Il prenait la place du jingle, et le tour suivant (un titre) le suivait. Sur la
station du test (blocs à :15 et :45, écran de fin d'heure), c'était **chaque bloc** : 144 paires musique-musique sur 48 heures, pour chaque graine.

**Décision.**
- **Au tour d'un élément d'habillage, seule une autre source d'habillage peut le remplacer** (`StandsIn`). Une source d'habillage est une source
  dont les éléments diffusables pendant l'heure ne comptent aucun titre musical (jingle, top, sweeper…). Au tour d'un titre, rien ne change :
  un autre titre ou un jingle peut toujours le remplacer, cela ne colle jamais deux titres. L'ajustement se fait donc par le choix du titre du
  tour suivant (toute source musicale du bloc, comme avant), ou par un jingle plus court ou plus long ; jamais en sautant le jingle.
- **Dernier recours.** Si, au tour du jingle, un titre d'une autre source a été refusé et que rien ne tient en respectant la séquence, le jingle
  passe quand même et le tour de titre suivant finit le bloc au plus près (titre du tour dont la fin tombe le plus près de +5 s), sans glisser
  d'autre jingle devant lui. Si le bloc finit alors hors de sa fenêtre (−5 s / +10 s), c'est écrit, comme les autres ajustements : note sur la
  dernière ligne du bloc (« alternance de la séquence gardée : fin du bloc +0:13 par rapport à 08:16:39 ») et conflit d'information (trou ou
  débordement sur le repère). Un trou court reste couvert par le bouche-trou, un léger débordement est coupé en fondu par le repère.
- Le cycle peut toujours s'arrêter (à 10 s ou moins de la cible sans rien qui finisse) ; la fenêtre et les règles de rotation valent comme avant.

**Identité du tirage.** Une séquence sans habillage n'a jamais de tour d'habillage, un remplissage sur une seule source n'a pas d'autre source : le
tirage ne passe par aucune branche nouvelle (aucun appel au hasard en plus ou en moins). Empreintes du LOG (lignes, départs, heures fixes, notes,
conflits) calculées sur `bf9a2fe` et épinglées : 4 horloges (horloge du constat avec une séquence pop, rock, électro et écrans intégrés ; musique
seule à trois sources avec écrans réservés ; remplissages sur une seule catégorie ; horloge standard) × graines 11, 23, 37 × 12 à 24 heures :
identiques après le correctif.

**Mesures** (horloge du constat, 5 graines × 48 heures) : 0 paire musique-musique (144 avant, par graine) ; toutes les heures dans la fenêtre
(−4,8 à +9,9 s) ; blocs devant les écrans de :15 et :45 de −4,1 à +10,0 s. Rejeu sur le vrai moteur (`AirSimulation`, deux heures) : alternance
tenue à l'antenne, aucun bloc muet, tops et écrans à heure fixe partis à leur heure.

**Reste connu (antérieur, inchangé).** Avec une catégorie musicale aux durées presque toutes égales (200 à 206 s), certaines cibles laissent un
reste qu'aucun titre ne peut finir : le bloc se comble alors de jingles avant de s'arrêter à 10 s de la cible. Mesuré sur 901 cibles : 244 hors de
la fenêtre avant, 247 après, mêmes longues suites de jingles. À reprendre à part si une station réelle le rencontre.

**Tests.** `FillSequenceAlternationTests` : alternance sur 48 heures × 5 graines (écrans à :15 et :45, écran de fin d'heure) ; fenêtre de chaque
heure et de chaque bloc devant un écran, ou écart écrit ; dernier recours (jingle gardé, titre suivant qui finit à +13 s, note et conflit) ;
rejeu moteur de deux heures ; empreintes sans habillage. Les tests d'alternance, de dernier recours et de rejeu échouent sur `bf9a2fe`.

## Complément 2026-11-17 (relecture) : alternance, seulement pour l'habillage court et seulement si une fin reste possible

**Constats de la relecture** (sondes sur 10 graines × 24 heures, horloge à écrans de :15 et :45 et horloge à repères souples) :
- **Bloquant.** Une source sans titre mais aux éléments longs (chronique en voice track de 1 à 3 min) comptait comme de l'habillage. La
  chronique était gardée, puis le titre suivant débordait de plus de 2 minutes sur l'écran à heure fixe ; au rejeu moteur, il était coupé
  après 17,5 s. Séquence pop, rock, chronique : blocs hors fenêtre 11 → 44, heures hors fenêtre 0 → 4.
- Une source mixte (titres et jingles) ne pouvait plus remplacer un jingle, même par un de ses jingles : heures hors fenêtre 36 → 62.
- La note « alternance de la séquence gardée » s'écrivait aussi quand l'écart avait une autre cause.

**Décisions.**
- **Habillage court** (`LogGenerator.IsImagingItem`) : jingle, top (`Id`) ou sweeper, d'au plus **60 s** (`ImagingMaxMs`). Une voix, une
  info, un flux, un tapis ou un élément de plus d'une minute n'en est pas : il ne sert pas de transition entre deux titres, et le garder déplace
  la fin du bloc de plusieurs minutes. Une minute couvre les promos et sweepers longs sans prendre les chroniques. Un tour d'habillage est le
  tour d'une source dont **tous** les éléments diffusables sont de l'habillage court ; une source mixte ou longue garde le comportement d'avant.
- **Filtre sur l'élément, pas sur la source** (`StandInFilter`, `PickRequest.Accept`) : au tour d'un habillage, une autre source du bloc peut
  encore le remplacer, mais seulement par son habillage court. Une source mixte fournit donc encore un jingle.
- **On ne refuse un titre que si garder l'habillage laisse une fin possible** (`KeepPossible`) : un élément de l'habillage du tour finit
  le bloc seul, ou, après lui, un élément du bloc qui n'est pas de l'habillage finit dans la fenêtre (durées seules, plafond de titres
  compris). Sinon, **comportement de `bf9a2fe`** : le titre d'une autre source finit le bloc, même s'il suit un titre. Quand un titre est
  refusé, l'habillage choisi est celui dont la durée laisse cette fin, **règles de rotation respectées** (`Keep`). S'il n'y en a pas (une
  séparation l'empêche), le tirage **reprend exactement comme avant** (`AllowTitles`) : les tentatives refusées n'ont rien tiré, la suite est
  celle de `bf9a2fe`. On ne paie jamais l'alternance en règles assouplies (le test des 72 heures × 4 horloges sans règle assouplie le garde).
- **Ce qui est écrit, et seulement là où c'est la cause.** Un élément qui prend la place de l'habillage du tour (comportement d'avant, faute
  d'habillage qui laisse finir le bloc) porte la note « à la place de l'habillage de la séquence : aucun ne laissait finir le bloc dans sa
  fenêtre ». Le dernier recours du premier correctif (habillage gardé, titre suivant au plus près, note « alternance de la séquence gardée »
  et conflit d'information) est retiré : il gardait l'habillage au prix d'un débordement, et la note s'écrivait aussi pour des écarts qui
  avaient une autre cause. Plus aucune phrase n'affirme que le bouche-trou couvre un trou : ce n'est vrai qu'avant une heure fixe, et s'il est
  configuré.

**Mesures** (sondes de la relecture, 10 graines × 24 heures ; `bf9a2fe` → `d2a3ba5` → ce correctif) :

| Séquence, horloge | heures hors fenêtre | blocs hors fenêtre | paires titre-titre |
|---|---|---|---|
| pop / jingle / rock / jingle / électro / jingle, écrans | 0 → 0 → 0 | 0 → 0 → 0 | 720 → 0 → 0 |
| idem, repères souples | 0 → 0 → 0 | 166 → 78 → 95 | 891 → 331 → 318 |
| pop / jingle, écrans | 0 → 0 → 0 | 0 → 0 → 0 | 719 → 0 → 0 |
| pop / jingle / rock / promo, écrans | 0 → 0 → 0 | 0 → 0 → 0 | 128 → 0 → 0 |
| pop / jingle / top / rock / jingle, écrans | 0 → 0 → 0 | 0 → 0 → 0 | 715 → 0 → 0 |
| mixte / jingle / rock / jingle, écrans | 36 → 62 → **36** | 51 → 104 → **51** | 0 → 0 → 0 |
| mixte / jingle / rock / jingle, repères souples | 25 → 52 → 22 | 91 → 200 → 87 | 82 → 110 → 81 |
| pop / rock / chronique, écrans | 0 → 4 → **0** | 11 → 44 → **11** | inchangé |
| pop / rock / chronique, repères souples | 22 → 44 → **22** | 238 → 271 → **238** | inchangé |

Les séquences mixte / jingle (écrans) et chronique ont un LOG **identique** à `bf9a2fe` (empreintes égales). Identité stricte des séquences
sans habillage : 1018 empreintes de la relecture (6 séquences × 3 horloges × 8 graines, reprises comprises), toutes égales. Rejeu moteur des
sondes (4 cas × 4 heures) : aucune paire titre-titre, aucun repère manqué (écart ≤ 20 ms), deux trous de 4,6 s et 1,8 s avant un écran à heure fixe (dans la fenêtre de −5 s, comme `d2a3ba5`).

**Ce qui n'est pas ce défaut : les jonctions entre blocs sur repères souples.** Sur l'horloge à repères souples, les paires titre-titre qui
restent (318 pour la séquence en alternance) sont à la frontière de deux remplissages : un bloc finit sur un titre (dernier tour du cycle ou
arrêt dans la fenêtre), le suivant repart au début de sa séquence, sur un titre. Le générateur ne relie pas la fin d'un bloc au début du
suivant ; c'était déjà le cas avant, à traiter à part si une station le demande. Les blocs hors fenêtre de cette horloge (−95 s au pire,
avant comme après) sont des trous avant un repère souple que le bloc suivant absorbe.

**Reste connu.** Les 11 blocs hors fenêtre de la séquence chronique (jusqu'à +2:26 sur un écran à heure fixe) existaient déjà dans `bf9a2fe`
et n'ont pas changé : après une chronique longue, aucun titre ne tient dans le reste. Ce n'est pas un effet de l'alternance.

**Tests.** `FillSequenceAlternationTests` : habillage gardé seulement si un titre peut encore finir le bloc (avec un titre de 3:07 :
alternance tenue ; sans lui : comportement d'avant, dans la fenêtre, et la note sur le titre qui prend la place du jingle) ; séquences chronique et mixte identiques à `bf9a2fe`
(empreintes, 3 graines × 24 heures) ; rejeu moteur d'une séquence chronique (graine 4, deux heures) sans titre coupé de plus que la fenêtre de
fin. Ces tests échouent sur `d2a3ba5` ; les tests d'alternance échouent toujours sur `bf9a2fe`.

## Complément 2026-11-18 (relecture, passe 2) : portée de l'identité, suites de jingles

**Source mixte : pas d'identité générale.** Au **tour d'une source mixte**, rien ne change (ce n'est jamais un tour d'habillage). Mais au **tour
d'un jingle**, une source mixte du bloc peut maintenant fournir un de ses jingles là où `bf9a2fe` aurait pris un de ses titres : le LOG diffère
alors. Les empreintes égales citées plus haut (séquence mixte / jingle sur l'horloge à écrans, 10 graines de la relecture, 3 graines du test)
valent pour ces graines-là, pas en général : sur l'horloge à repères souples, 3 graines sur 10 diffèrent (pour l'une, 19 heures hors fenêtre
contre 21 avant). Les phrases « une source mixte garde le comportement d'avant » et « séquences mixte identiques » ci-dessus se lisent donc
« au tour de la source mixte », et « pour les graines mesurées ».

**Suites de jingles de l'étape 3 (antérieures, à traiter à part).** Quand le moindre titre du tour déborderait de beaucoup, l'étape 3 de
`PickToFit` glisse un élément plus court d'une autre source (un jingle) et compte sur le tour suivant pour finir. Si le reste ne se finit
toujours pas, cela se répète : jusqu'à 86 jingles de suite sur une catégorie aux durées presque égales (balayage de 901 cibles, voir plus haut),
et des suites de 5 jingles ou plus sur les horloges à repères souples des sondes (environ 150 sur 240 heures, avant comme après). Ce
comportement existait dans `bf9a2fe` et n'est pas changé par ce correctif (le filtre de l'alternance n'y retire que des titres) ; il reste à
traiter séparément.

## Complément 2026-11-17 : LOG modifiable sur une heure chargée et « Recharger l'heure » (contrat 1.35)

**Constat.** Une heure chargée dans la playlist d'antenne avait un LOG en lecture seule : pour corriger un titre de l'heure en cours, il fallait
retoucher la playlist ligne par ligne, et le LOG gardait une version qui n'était plus celle de l'antenne.

**Décision.** Le LOG d'une heure chargée de la liste principale se modifie comme celui d'une heure planifiée, **par les routes du LOG seulement**
(remplacer, retirer, déplacer, insérer) ; la playlist d'antenne **ne change pas** tant que l'opérateur ne demande pas « Recharger l'heure ».
Rien ne bouge à l'antenne sans son geste.
- Restent refusés : l'import, la suppression dans la médiathèque, les voix (poser une voix, une ligne voice track ou portant une voix),
  le retrait d'un écran, les lignes d'un écran intégré, une heure libre, une ligne déjà passée ou à l'antenne (état lu dans la playlist du
  serveur), une ligne sautée. Condition posée sur l'heure : `State == 0`, ou `State == 1` et liste principale et appel des routes du LOG
  (`LoadedHourEdit`) et heure non libre.
- Suivi : `LogHourRow.LoadedVersion` (et `LogHourDto.LoadedVersion`) est la version que la playlist joue (posée au chargement, à « Régénérer
  la suite » quand la playlist suivait déjà le LOG, et au rechargement ; remise à null quand l'heure est rendue). `Version > LoadedVersion` :
  l'heure est « LOG modifié » ; chaque édition écrit une note d'information (`LoadedHourReload.EditedWhileLoaded`). Une heure chargée avant ce
  suivi prend sa version à sa première édition. `LogHourRow.DroppedEntryIds` garde les lignes de playlist dont la ligne de LOG a été retirée
  ou remplacée : elles sortiront au rechargement.

**« Recharger l'heure »** (`POST S/log/hours/{hour}/reload`, droit `antenne.heures`, audit `log.reload`) : un **rapprochement**, pas un
remplacement (`LoadedHourReconciliation`, pur, frère de `LoadedHourTail`) :
- l'**ancre** est la dernière ligne intouchable jusqu'à la dernière ligne de l'heure : ce qui joue, ce qui est passé, une ligne préchargée, un
  départ à moins de 20 s, une heure fixe à moins de 45 s, des extraits montés et leurs titres, tout un écran intégré dont une ligne est
  intouchable. Avant elle et elle comprise, rien ne bouge ;
- après l'ancre, l'ordre du LOG : une ligne de playlist liée à sa ligne de LOG est **réutilisée** (même identifiant, mêmes retouches, même lien de
  facturation des écrans, préchargement non perturbé) ; une ligne ajoutée au LOG entre ; une ligne retirée ou remplacée sort ; une ligne ajoutée
  au LOG avant ce qui ne bouge plus ne passe pas (état 3, note « non diffusé : ajouté au LOG après son passage ») ;
- les lignes ajoutées à la main restent, ancrées après la ligne qui les précédait (Q1, `keepManual`) ; une ligne retirée à la main ne revient
  jamais (Q2) ; une ligne de l'heure que le LOG ne connaît pas reste ;
- heures imposées : celles du LOG, mais jamais une heure que la playlist de l'heure ne porte plus (retirée au chargement : heure calée, chargée
  en entier, après une heure libre), ni une heure à moins de 45 s ; une ligne dont l'heure est déjà celle du LOG ne change pas. Une heure ne
  revient donc jamais d'elle-même ;
- l'aperçu prévient : voix calée sur une voisine qui change, silence devant un repère souple atteint plus tôt, heure fixe qui coupera davantage.

Atomicité, comme « Régénérer la suite » : tout sous le verrou du chargeur (aucun tirage, donc pas de verrou de génération) ; aperçu avec un jeton
qui résume la décision (version du LOG, lignes qui entrent, sortent, bougent, changent d'heure, trop tardives, adoptées) ; refus si un studio
tient l'antenne (relu avant le rapprochement), si le jeton ne correspond plus, si l'antenne a bougé entre la lecture et le rapprochement (ligne
partie, préchargée, retouchée, glissée devant) ; heure passée, pas chargée, libre, qui suit une heure libre encore à l'antenne, ou qui joue
avant son heure. La playlist d'abord, en une fois ; le LOG ensuite, par `UPDATE … WHERE Version = @lue` : si le LOG a changé entre-temps, ou si
la base tombe, la playlist reste rapprochée et le rechargement suivant **adopte** les lignes de l'heure venues du LOG sans ligne de LOG (même
élément, même fichier) : jamais de doublon. Deux rechargements de suite : le second répond « rien à recharger ».

Ce qui suit sans travail de plus : secours (il lit la playlist), as-run (clé par ligne de playlist), reprise après redémarrage (la playlist est
persistée), postes multiples (jeton, synchronisation du domaine `log`).

**Tests.** `ReloadLoadedHourTests` (édition, refus, rapprochement, trop tardif, ajouts et retraits à la main, aperçu périmé, studio, heure libre,
coupure, suivi des heures anciennes), `ReloadLoadedHourAirTests` sur le vrai moteur en temps simulé avec l'as-run : heure qui joue (12 et 33 min),
écran pub intégré à 15:00 en heure fixe, juste avant le top fixe de l'heure suivante, après une heure libre, coupure de la base pendant le
rechargement, deux rechargements de suite ; aucun silence, rien de retiré ne part, le top suivant part à l'heure.

## Complément 2026-11-17 (relecture) : « Recharger l'heure », lignes figées, LOG modifié et éléments absents

- **Ligne figée en lecture seule dans le LOG (bloquant de la relecture).** Remplacer, retirer ou déplacer dans le LOG une ligne que la playlist ne
  bougera plus (préchargée, à l'antenne, départ à moins de 20 s, heure fixe à moins de 45 s, extraits montés, écran commencé) est refusé : « Cette
  ligne est déjà préparée à l'antenne […] modifiez-la dans la playlist d'antenne ». Même règle que l'ancre du rechargement
  (`LoadedHourReconciliation.Anchor`, partagée). Avant, la ligne figée passait et son remplaçant entrait aussi : deux titres. Défense : une ligne figée
  sortie du LOG quand même (course, ancien poste) passe, l'aperçu le dit, et la ligne ajoutée devant les lignes de la suite arrive trop tard (état 3).
- **« Régénérer la suite » refusée tant que le LOG est modifié** (`Version > LoadedVersion`) : elle ramenait l'ajout de l'opérateur en tête et gardait
  la ligne retirée. Recharger d'abord, ou annuler les retouches.
- **Ligne de l'heure inconnue du LOG** (venue du LOG, sans ligne de LOG, non adoptée) : elle **sort** au rechargement si elle n'est pas figée ; avant,
  elle restait (une ligne retirée pendant une coupure passait quand même).
- **LOG relu juste avant la playlist**, sous le verrou du chargeur : une édition arrivée depuis la lecture arrête le rechargement. La prise d'heure
  transactionnelle fermera le reste de la fenêtre.
- **Élément absent** (supprimé, fichier manquant, hors diffusion) : la ligne ajoutée au LOG n'entre pas (état 3, « non diffusé : élément absent de la
  médiathèque »), l'aperçu le dit. La suppression dans la médiathèque traite aussi les lignes ajoutées au LOG d'une heure chargée (état 0), jamais
  celles que la playlist joue déjà.
- **Heure qui suit une heure libre encore à l'antenne** : son LOG ne se modifie pas (la garde de recalage lit les heures prévues de ce LOG, qu'une
  édition recalcule).
- `DroppedEntryIds` sans borne (texte long) : aucune ligne sortie du LOG n'est oubliée.

Tests : `ReloadLoadedHourReviewTests` (rejeu sur le vrai moteur avec la 1re et la 2e ligne préchargée : refus, puis remplacement forcé en base, seul
l'ancien titre passe ; régénération refusée et version jouée gardée ; ligne inconnue sortie ; édition pendant le rechargement ; élément absent ;
suppression dans la médiathèque ; ancre à 20 s et écran entier ; liste sans borne).

## Complément 2026-11-17 (deuxième relecture) : une ligne inconnue du LOG reste, sauf empreinte

- **Bloquant B2** : faire sortir au rechargement toute ligne de l'heure inconnue du LOG vidait la suite écrite par « Régénérer la suite » quand le
  LOG n'avait pas pu s'écrire (17 lignes, antenne muette jusqu'au top, aperçu muet). Même chemin pour toute playlist écrite avant le LOG
  (redémarrage avant l'écriture différée, retour arrière du recalage d'une heure libre). Désormais une telle ligne **reste** (« inconnu du LOG de
  l'heure »), sauf si son identifiant est dans `DroppedEntryIds`, ou si le LOG a retenu l'**empreinte** (élément) d'une ligne non chargée (état 0)
  retirée pendant que l'heure est chargée (`m<élément>` dans la même colonne) : seule la ligne orpheline de même élément sort, une par empreinte.
- **Défense** : un rechargement qui retirerait une ligne ni dans `DroppedEntryIds`, ni reconnue par une empreinte, ni demandée (ajouts à la main sans
  « garder ») est refusé, en le disant. Jamais une fin d'heure vidée en silence.
- **Retraits gardés jusqu'à l'écriture de la playlist** : `DroppedEntryIds` ne se vide (et la version jouée n'avance) qu'une fois la playlist
  écrite en base (`PlaylistStore.FlushAsync`, 5 s au plus) ; sinon l'heure reste « LOG modifié » et le message le dit.
- **C6** : l'aperçu annonce aussi un trou avant une heure fixe (silence si le bouche-trou ne trouve rien) et une fin d'heure qui tombe avant le top
  quand rien n'est prévu après.
- Poste : seules les lignes que le LOG dit sûrement intouchables sont grisées (sautées, voix) ; « à l'antenne » ou « préparée » se juge sur la
  playlist du serveur, qui refuse en le disant (l'heure prévue du LOG se trompe quand l'antenne est en retard).

Tests : `ReloadLoadedHourReviewTests` (sur le vrai moteur : suite régénérée sans son LOG puis rechargée, aucune ligne tirée ne sort, aucun silence,
top à l'heure ; coupure puis retrait de la ligne du LOG, elle ne passe jamais ; ligne inconnue gardée puis retirée par empreinte ; trou avant
l'heure fixe ; fin d'heure avant le top).

## Complément 2026-11-17 (troisième relecture) : lien en attente plutôt qu'empreinte d'élément

- **C8** : l'empreinte par élément pouvait faire sortir une autre occurrence légitime (titre déjà tiré par une régénération sans LOG, ajouté puis
  retiré du LOG). Remplacée par un **lien en attente** : avant de toucher la playlist, le rechargement écrit sur chaque ligne qui entre (état 0)
  l'identifiant de sa ligne de playlist (`NewId`). Après une coupure, l'orpheline est adoptée par cet identifiant, et par lui seul ; retirer cette
  ligne du LOG met cet identifiant dans `DroppedEntryIds`. Rien ne sort jamais par son seul élément. Base injoignable pour ce lien : rien n'est rechargé.
- **Écriture en base de la playlist** : `DurableWriter.FlushWrittenAsync` ne répond vrai que si la file s'est vidée sans écriture écartée par la
  base. Tant que ce n'est pas le cas, les lignes entrées gardent leur lien en attente (état 0), la version jouée et `DroppedEntryIds` ne bougent pas :
  après un redémarrage qui relirait la playlist d'avant, le rechargement suivant les fait entrer de nouveau ; sans redémarrage, il les adopte.
- **Régénération dont le LOG n'a pas pu s'écrire** : un incident « programmation » le dit (lignes inconnues du LOG, gardées au rechargement).

Tests : `ReloadLoadedHourReviewTests` (titre tiré ajouté puis retiré du LOG : il reste ; incident ; playlist pas encore écrite : heure toujours
« LOG modifié », retraits gardés, lien en attente, aucune double entrée).

Quatrième relecture (même jour) : un lien en attente n'adopte qu'une ligne de la même heure, venue du LOG et du même élément ; sinon il est ignoré et
la ligne entre de nouveau (un identifiant pré-attribué jamais écrit pouvait être redonné après un redémarrage et pointer sur une autre heure). Au
démarrage, `PlaylistStore` fait aussi repartir `NewId` au-dessus des liens en attente du LOG.

## Compléments : le poste

### Heure libre (2026-11-11, contrat 1.29)

**Poste (poste, même jour).** Contrat 1.29. `ILogStore.SupportsFreeHours`, `SetHourFreeAsync`, `RemoveScreenFromHourAsync`
(`ApiLogStore` : jamais la route d'un serveur de moins de 1.29 ; un 404 sans corps d'erreur se lit « serveur trop ancien » ; `DemoLogStore` : mêmes
refus et même effet que le serveur). Programmation › LOG :
- bouton **Heure libre** / **Rendre ordinaire** dans l'en-tête de l'heure choisie, masqué face à un serveur plus ancien, grisé avec la raison sur une
  heure chargée, passée ou non générée ; marquer demande une confirmation (« Passer l'heure 20:00 en heure libre ? », rouge quand des heures fixes
  internes sont retirées), démarquer non ;
- état « HEURE LIBRE » dans le résumé de l'heure et sur une puce de son en-tête ; son débordement n'est plus écrit en ambre ;
- **bandeau** de l'heure libre (`FreeHourRules.Banner`), calculé avec la règle du chargeur (`FreeHourRules.ExpiredCount`) sur le plan de l'heure et
  de la suivante (la première heure du lendemain est lue quand la dernière heure du jour est libre) : « Heure libre : elle dure 63:20 et passera en
  entier. L'heure de 21 h reprendra à 21:03:20 sur « Titre » ; 2 lignes de 21 h ne passeront pas (« Top », « Jingle »). » ;
- **Retirer de l'heure…** sur l'en-tête d'un écran pub intégré, et « … » › **Retirer cet écran de l'heure…** quand la liste d'un écran est affichée,
  avec une confirmation rouge qui nomme l'écran et ses lignes ; `SelectedScreenHint` le rappelle sur une ligne d'écran.
Tests headless `FreeHourTests` (gestes selon la version du serveur, confirmation, bandeau, état, heure chargée, retrait d'un écran, magasin de l'API
devant un faux serveur 1.29, 1.28 et 1.29 sans la route).  Documentation : [Heure libre](../guide/programmation/heure-libre.fr.md).

### Heure libre, relecture (2026-11-11)

**Poste (relecture, même jour).** Contrat recopié (`FreeHourRules.ResumeIndex`, `OverrunAdvice`). Le bandeau applique `ResumeIndex` (jamais au milieu
d'un écran). La confirmation du marquage dit exactement ce qui est garanti (fin réelle, même si elle change ; seul un événement à heure fixe coupe
encore). « Régénérer l'heure » sur une heure libre dit que la marque disparaît. Liste d'un écran affichée : « Retirer cet écran de l'heure… » est
grisé quand l'heure principale est chargée (les heures principales du jour sont lues avec la liste). Démonstration : mêmes refus que le serveur
(heure suivante déjà chargée, phrase du retrait d'écran). Tests `FreeHourTests` indépendants de l'heure réelle (demain 10:00), plus la confirmation de
« Régénérer l'heure » et le geste grisé dans la liste d'un écran.

### Heure libre sur une heure déjà chargée (2026-11-17, contrat 1.31)

**Poste.** Contrat 1.31 (`FreeHourOnAirRules` : `FirstContractMinor`, `ImminentGuard`, `BeforeItsStart`, `TooOld` ; `FreeHourRules.OverrunAdvice`
ne dit plus qu'un événement coupe). `ILogStore.SupportsLoadedFreeHours` (serveur 1.31 ou plus récent). Sur une heure chargée, le bouton « Heure libre » /
« Rendre ordinaire » est actif tant que son top est à plus de 20 s ; sinon grisé avec sa raison (« L'heure a commencé à l'antenne… ») ; face à un serveur
1.29 à 1.30, grisé avec la raison « contrat 1.31 requis » ; jamais d'appel de la route pour une heure chargée à un serveur qui ne le sait pas. Le serveur
juge sur la playlist et peut refuser : sa phrase est affichée telle quelle. La confirmation dit que l'heure est déjà dans la playlist d'antenne et que la
règle s'applique tout de suite ; face à un serveur 1.31, elle ne dit plus qu'un événement à heure fixe coupe (face à un plus ancien, si). Démonstration :
un serveur 1.31 (`LoadedFreeHours`), mêmes refus jugés sur l'horloge. Tests `FreeHourTests` : heure chargée marquée après confirmation, heure commencée
grisée, serveur plus ancien grisé avec sa raison, magasin de l'API (même route, refus du serveur rendu tel quel).

### LOG modifiable sur une heure chargée et « Recharger l'heure » (2026-11-17, contrat 1.35)

Règles et serveur : complément du même jour dans l'ADR-0011. Côté poste :
- **Programmation › LOG** : face à un serveur 1.35 (`ILogStore.EditsLoadedHours`), les lignes d'une heure chargée de la liste principale, ni libre ni
  passée, se remplacent, se retirent, se déplacent et s'insèrent (`LogHourViewModel.IsLogEditable`) ; les voix, l'import et les lignes d'écran restent
  sur l'ancienne règle. Nouvelle phrase d'aide sous la barre. L'heure dont le LOG a changé depuis son chargement porte la puce **LOG MODIFIÉ** et le
  bouton **Recharger l'heure** (aperçu, confirmation qui reprend les phrases du serveur, rouge quand un spot sort, jeton renvoyé).
- **Antenne** : l'en-tête d'une heure dont le LOG a changé porte la puce et **RECHARGER…** (aussi dans le clic droit de la ligne et le menu HEURES) ;
  l'état est relu à chaque changement du domaine de synchronisation `log` et quand une heure arrive dans la playlist ; une alerte, une seule fois par
  heure et version jouée. Rien ne se recharge sans geste de l'opérateur.
- **Coupure** : une confirmation sans réponse dit « peut-être » (`GenerationOutcome.ReloadUnknown`) et relit, jamais « refusé ».
- **Repli** : serveur de moins de 1.35, ou route absente (404 sans corps) : log d'une heure chargée en lecture seule, ni puce ni bouton, la route n'est
  jamais appelée (`LoadedHourReload.TooOld`).
- La démonstration se comporte comme un serveur 1.35 (`DemoLogStore.EditsLoaded`).

Tests : `ReloadLoadedHourTests` (poste headless : LOG modifiable, puce, rechargement confirmé, repli ; Antenne : puce, confirmation rouge, « peut-être » ;
magasin de l'API devant un faux serveur : route, serveur ancien, route absente, délai).

Relecture (même jour) : côté poste, une ligne d'une heure chargée qui ne se modifie plus est grisée avec sa raison sous la barre des gestes
(`LogEditorViewModel.LoadedLineBlock` : sautée ou trop tardive, voix, déjà passée, à l'antenne ou l'une des deux suivantes, prévue d'après le LOG ; le
serveur juge sur sa playlist et refuse aussi) ; « Régénérer la suite » est grisée tant que le LOG est modifié, avec la raison du serveur
(`LoadedHourReload.RegenerateAfterEdit`) ; les lectures des heures modifiées de l'Antenne qui se croisent ne gardent que la plus récente.

Deuxième relecture (même jour) : le poste ne grise plus d'après l'heure prévue du LOG (fausse quand l'antenne est en retard ou en avance) ; seules
les lignes sautées ou trop tardives et les voix sont grisées, le reste est jugé par le serveur sur sa playlist, qui refuse en disant pourquoi.

### 2026-11-11 (deuxième relecture) : la garde respecte la playlist, AUTO seulement

Côté serveur (détail dans l'ADR-0011 du serveur, même complément) : la garde part des lignes de l'heure suivante présentes dans la playlist, dans
leur ordre ; une ligne retirée par l'opérateur ne revient jamais, une ligne ajoutée ou déplacée à la main garde sa place ; seules les lignes que la
garde ou le chargement ont sautées (état 3, note « non diffusé : heure libre… ») peuvent revenir. Le log est écrit avant la playlist (échec : playlist
inchangée, nouvel essai 30 s plus tard). Sans heure libre, ni verrou ni requête ; le verrou du chargeur n'est jamais attendu depuis la boucle de la
station. La garde n'agit qu'**en AUTO** : rien en ASSIST, en LIVE, en pause, quand un studio local tient l'antenne, ni sur le flux de secours.

Cas limites, dits tels quels dans la documentation : PLAY NEXT pendant l'émission fait partir la ligne de reprise prévue à la fin annoncée, puis
reviennent juste après elle les lignes prévues à partir de l'arrêt ; une fin avancée à moins de 20 s de maintenant suit le même chemin.

**Poste.** La confirmation du marquage dit que le recalage n'a lieu qu'en AUTO (en ASSIST, en LIVE, en pause ou avec un studio local, l'heure
suivante garde son dernier calage). `FreeHourTests` vérifie la phrase. Contrat inchangé (1.29).

### 2026-11-17 : plusieurs lignes choisies et retrait groupé dans le LOG

**Constat.** Dans Programmation › LOG on ne retire qu'une ligne à la fois : vider la fin d'une heure ou faire de la place à une émission
demande autant de gestes que de lignes.

**Décision (poste).**
- **Sélection** : la ligne choisie reste la ligne courante ; la sélection est un ensemble de lignes désignées par leur numéro (les lignes sont
  reconstruites après chaque opération). Ctrl+clic (Cmd+clic sur macOS) ajoute ou enlève une ligne, Maj+clic et Maj+↑ / ↓ étendent depuis
  l'ancre (lignes des heures dépliées, d'une heure à l'autre), Ctrl+A prend toute l'heure choisie, Échap ou un clic simple reviennent à une
  ligne. Une relecture (synchronisation, opération) garde la sélection tant que la ligne courante reste la même. Les lignes choisies portent un
  fond **et** une coche écrite ; la barre d'actions dit « 5 lignes choisies · 14:00 et 15:00 » et le bouton « Retirer 5 lignes ».
  Remplacer, Monter et Descendre ne portent que sur une ligne : grisés quand plusieurs sont choisies.
- **Retrait groupé** : Suppr ou « Retirer N lignes ». La confirmation est écrite avec la règle partagée `LogBulkRemoval` (ADR-0011 du serveur,
  même date) : combien de lignes partent, lesquelles heure par heure, et celles qui ne seront pas retirées, regroupées par raison (heure
  chargée, écran pub, déjà passée, voix enregistrée). Seules les lignes annoncées comme retirées sont envoyées, en **une** demande
  (`POST S/log/entries/remove`). Si le serveur en garde une de plus (son heure, son état), le poste le dit ligne par ligne, dans la barre d'état
  et en entier dans une information. Le code est isolé dans `LogEditorViewModel.Selection.cs`, `LogPageViewModel.Selection.cs`,
  `LogPage.Selection.cs` et `DemoLogStore.BulkRemoval.cs` ; les fichiers existants ne reçoivent que des points d'accroche d'une ligne.
- **Sans réponse** (délai, coupure, mandataire, erreur interne) : `LogRemovalUnknownException`, jamais un refus. Le poste relit le log et dit
  ce qu'il y trouve (« le log relu le confirme : les 3 lignes sont retirées », « toujours dans le log relu : recommencez si elles doivent
  partir », ou « peut-être retirées » quand la relecture échoue aussi). Il ne redemande jamais de lui-même.
- **Serveur plus ancien que 1.32** : le retrait de **plusieurs** lignes est grisé, avec sa raison en infobulle (« Ce serveur est trop ancien
  pour retirer plusieurs lignes d'un coup… : retirez-les une à une »), et la route n'est jamais appelée ; un 404 sans corps se lit aussi
  « trop ancien », rien n'est parti. Le retrait d'une ligne seule reste le geste d'avant. Écarté : retirer ligne par ligne par l'ancienne
  route. Ce serait N écritures et N versions de l'heure, sans les protections « passée » et « voix enregistrée » (l'ancienne route ne les
  connaît pas), et une coupure au milieu laisserait un retrait à moitié fait que le poste ne saurait pas décrire. Le serveur se déploie
  d'abord : la limite ne dure que le temps de la mise à jour.

**Déplacer plusieurs lignes** : pas fait, voir l'ADR-0011 du serveur (heures fixes, sélection non contiguë ou sur deux heures, écrans,
glisser-déposer d'une seule ligne). Avec plusieurs lignes choisies, Monter et Descendre sont grisés plutôt que de ne déplacer que l'une d'elles.

**Tests.** `BulkRemovalTests` (poste headless, démonstration) : Ctrl+A puis Suppr, confirmation et une seule demande ; Maj+↓ / ↑, Ctrl+clic et
Maj+clic à la souris sur deux heures, Échap ; serveur trop ancien grisé avec sa raison et retrait d'une ligne inchangé ; réponse perdue après ou
avant le retrait (relecture, jamais « refusé ») ; lignes gardées par le serveur nommées avec sa raison ; magasin de l'API devant un faux
serveur (route et corps, serveur 1.30 jamais appelé, 404 sans corps, coupure, 502 et 500 = « peut-être », 400 écrit = refus).
`LogBulkRemovalTests` (règle et phrases, copié du serveur).

### 2026-11-17 (relecture) : sélection gardée à la relecture, clic simple, liste d'un écran

- **Relecture** (F5, synchronisation, chargement) : la sélection est gardée par numéro de ligne. La ligne choisie passe un instant à vide pendant
  que la journée se reconstruit (`IsBusy`) puis revient ; les lignes marquées qui n'existent plus sortent d'elles-mêmes. Si la ligne courante a
  disparu, on revient à la ligne que la relecture choisit.
- **Clic simple sur la ligne courante** alors que plusieurs lignes sont choisies : la liste ne change pas sa sélection, le poste revient donc
  lui-même à cette seule ligne. Tant que plusieurs lignes sont choisies, aucune ne se glisse seule (`CanDragEntry` faux).
- **Liste d'un écran pub** (sélecteur LISTE) : la confirmation nomme les spots qui quittent l'écran et leur campagne (« PUB · nom » écrit
  par la génération), et rappelle que les campagnes gardent leurs réservations (le relevé comptera un passage de moins).
- **Réponse partielle du serveur** (panne sur une heure, voir l'ADR-0011 du serveur) : les lignes gardées « erreur du serveur… (réessayez) »
  sont nommées comme les autres ; une heure écrite que le serveur n'a pas pu relire fait relire la journée.
- **Confirmation** : « une écriture par heure » au lieu de « en une seule fois », et « les lignes qui suivent partent plus tôt, jusqu'à la
  prochaine heure fixe ».
- **Démonstration** : le retrait groupé cherche aussi dans les listes d'écran, et les copies de l'heure principale suivent.

Tests ajoutés : `BulkRemovalTests` (relecture qui garde la sélection, clic simple et glisser, liste d'un écran) ; les deux premiers échouent
sans le correctif.

### 2026-11-17 (deuxième relecture) : la relecture ne touche plus la sélection

Pendant une relecture (`IsBusy`), la ligne choisie passe à vide puis sur la première ligne de l'heure (repli de l'affichage) avant de revenir :
ce repli vidait la sélection quand la ligne courante n'était pas la première. Désormais aucun changement de ligne choisie pendant une relecture
ne touche la sélection ; la relecture finie, `ReconcileAfterReread` oublie les lignes disparues et remet la ligne courante d'accord (elle-même si
elle est marquée, sinon la première ligne marquée qui reste, sinon la seule ligne choisie). Test : Maj+↓ ×2 depuis la deuxième ligne, puis F5.
