# ADR-0032 — Migration de la base mAirList vers le schéma Radio

[English](0032-migration-mairlist.md) · **Français**

**Date** : 2026-09-22 · **Statut** : accepté (complété le 2026-09-30 et le 2026-10-30) · **Demande** : reprise d'une station exploitée sous mAirList

## Contexte
Une base mAirList (schéma v24) porte toute la connaissance de l'antenne : des milliers d'éléments avec leurs marqueurs et attributs,
le classement en dossiers, les réglages de rotation, les modèles musicaux et les modèles d'heure, la grille, les écrans pub et leurs
campagnes, les restrictions de diffusion et souvent plus d'un million de lignes d'as-run. Les mécanismes de mAirList et leur
correspondance chez nous sont décrits dans `docs/migration-mairlist.md`. Il faut la reprendre sans perte
explicable et pouvoir recommencer.

## Décision
- **Un importateur dans le serveur** (`Radio.Server.Core.Migration`, commande `radio-server migrate-mairlist <station> --source … --root …`) qui lit la
  base mAirList par une connexion MySQL séparée (jamais d'écriture côté source) et écrit par les services existants (`SchedulingService`,
  `EventService`) pour bénéficier de leurs validations. **Idempotent** : relancer met à jour (éléments par empreinte de chemin, catégories,
  horloges, séquences, listes, campagnes par code ou nom) ; l'as-run n'est repris qu'une fois. **Tout ce qui ne se traduit pas est écrit
  dans le rapport** (compteurs + avertissements dans un fichier), jamais perdu en silence. `--dry-run` compte sans écrire.
- **Un dossier = une catégorie**, arbre conservé, famille (type d'élément) donnée par le dossier racine (MUSIQUE, HABILLAGE, PUB, VOICE
  TRACK, FLUX, SCRIPT, sinon autre) et affinée par le nom (SWEEPERS → sweeper, TOP HORAIRE → indicatif). Codes lisibles sans accents ni
  préfixe numérique (« 1 Nouveauté » → `NOUVEAUTE`), dédoublonnés par suffixe. Un élément dans plusieurs dossiers prend le dossier de
  rotation le plus prioritaire puis le premier hors corbeille ; les autres appartenances sont signalées, pas modélisées : les catégories
  suffisent au générateur. (Familles et dossiers de rotation venaient d'abord d'identifiants de dossiers de la première base reprise :
  voir le complément du 2026-10-30.)
- **Chemins** : `storages.defaultLocation` (`D:\mairlist\<Stockage>`) est re-basé sur `--root` (`/srv/audio/<Stockage>`), le
  nom de fichier relatif suit ; une racine de scan par stockage. Présence des fichiers vérifiée à l'import (`IsMissing`), sauf
  `--no-check-files` ; le scan `--keep-metadata` complète ensuite format, analyse et forme d'onde **sans écraser les titres, artistes,
  albums et années curés** (nouvelle option du scanner, ADR-0002 inchangé pour les fichiers nouveaux).
- **Éléments** : `totalduration` → durée ; marqueurs en secondes → ms (CueIn/Out, StartNext → segue, Ramp1-3 → intro 1-3, HookIn/Fade/Out,
  Outro, FadeOut → durée de fondu depuis la fin, FadeIn → durée depuis le cue-in, Loop) avec **abandon des paires incohérentes** plutôt
  qu'une correction ; `amplification` → gain forcé ; attributs → champs (Année, Genre, BPM, Mood, Langue, ISRC, Album, Album Artist,
  Éditeur, Copyright/Label, Compositeur, Lyricist), le reste dans le commentaire. Restrictions 168 h : **mAirList compte du lundi 0 h,
  nous du dimanche** (`System.DayOfWeek`) ; conversion vérifiée sur des affectations de fin de semaine. Commandes (scripts
  `.mls`) et flux (URL absente de la base) sont importés **désactivés** avec la raison en commentaire.
- **Réglages** : séparations en heures → minutes, pénalités mAirList × 10 (échelle de l'ADR-0027), `MaxPenalty` idem ; les surcharges
  `SchedulerSettingsOverride=on` d'un dossier s'appliquent à sa catégorie **et à ses descendants** sans surcharge propre.
- **Programmation** : `musictemplates` → séquences (blocs → catégories ; un item fixe dans une séquence est signalé) ; `templates` →
  horloges par un compteur de temps qui suit la structure : StartOfHour → repère souple 0, Random → tirage dans la catégorie,
  MusicBlock → remplissage jusqu'au temps cumulé (bloc n), sous-playlist → réservation du temps de l'écran à son heure projetée
  (H+15, H+45) **sans repère après lui** (un repère souple ferait attendre en silence quand le bloc finit tôt ; le FixTime cosmétique des écrans n'est pas repris), Advertising → `AdBreak`, AutoHookContainer → `AutoHook`,
  MusicFill → remplissage fin d'heure, EndOfHour → repère souple 60:00, Specific → élément fixe (heure fixe = repère souple).
  `subplaylists` → listes d'écran nommées d'après leur minute (durée cible ; codes `ECRAN15`, `ECRAN45` depuis le complément du 2026-10-30) **et un événement horaire `InsertList … timing=Normal`** à la minute de l'écran (en suivant : l'écran part à la fin du titre en cours, comme le conteneur mAirList après le bloc musical),
  comme l'ADR-0020 le prévoit. Affectations `Default` → grille (jour mAirList % 7), séquence de la même case ; `Special` signalé
  (une règle récurrente ne devient pas une exception datée toute seule).
- **Campagnes** : une ligne `item_campaigns` = une campagne (nom = titre du spot · date de début si pas de description), écran par
  numéro de bloc → liste, priorité et activation reprises.
- **As-run** : `playlistlog` en flux, heure locale de la station → UTC, source `mairlist`, clé `ml:<uniqueid>`, auditeurs 0 = inconnu ;
  compteurs `PlayCount` / `LastPlayedAt` recalculés : la mémoire de séparation existe dès le premier jour.

## Écarté
- **Rejouer les scripts mAirList** ou deviner les URL de flux : hors base ; ils sont désactivés et listés, à recréer en actions.
- **Dossiers virtuels pour les appartenances secondaires** : peu de cas, et le tirage se fait par catégorie ; à revoir si un usage
  (mix, playlist thématique) l'exige.
- **Reprendre `playlist` (2 M lignes)** : ce sont des heures déjà jouées ou planifiées par mAirList ; l'as-run suffit à l'historique et
  la génération se rejoue chez nous. Une comparaison heure à heure reste possible depuis la base source pour la vérification.
- **Importer les comptes** (deux superadmins) : les comptes du serveur existent déjà avec leurs rôles.

## Conséquences
- `MairListSource` (MySqlConnector, lecture seule), `MairListSnapshot`, `MairListImporter`, `MairListImportReport` ; `ScanOptions.KeepMetadata`
  et `scan --keep-metadata` ; option CLI `--source/--root/--prefix/--dry-run/--no-asrun/--asrun-from/--no-check-files`.
- Procédure dans `docs/migration-mairlist.md` (export des tables utiles, base `mairlist_src`, correspondance, simulation, import, scan, vérification).
- Tests : photographie en mémoire (SQLite) couvrant chaque famille, relance sans doublon, simulation, codes.

## Complément du 2026-09-30 — `AllFromSubPlaylist` devient un créneau Écran

- **Constat** : l'écran importé comme simple réservation de temps (événement `InsertList` à :15 / :45) n'était visible ni dans l'heure générée
  ni dans la playlist d'avance, contrairement à mAirList (retour d'exploitation : « je n'ai pas les écrans pubs H15 et H45 »).
- **Décision** : `AllFromSubPlaylist` (et `SubPlaylistContainer`) d'un modèle d'heure de la liste principale devient un créneau
  **« Écran (liste séparée) »** (`ListInsert`) vers la liste importée de la sous-playlist, **enchaîné** (ni heure fixe, ni repère : l'écran suit
  le bloc musical, comme le conteneur mAirList), libellé = nom de la sous-playlist. Le compteur de temps de l'import garde la projection de
  l'écran à sa minute pour les bornes des blocs suivants (« Bloc 2 jusqu'à 44:20 » inchangé). Les événements « Écran <code> » restent
  créés : ils n'insèrent pas un écran intégré (complément ADR-0011 du 2026-09-30, « écrans dans l'heure »). Un `AllFromSubPlaylist` dans une
  horloge d'écran, ou vers une sous-playlist non importée, garde l'ancien comportement (temps réservé) et est signalé.
- **Horloges déjà importées** : `radio-server clock screens <station> --from-mairlist --source "…Database=mairlist_src…"` relit les
  modèles d'heure de la base d'origine et ajoute les créneaux Écran aux positions des `AllFromSubPlaylist` (juste après le créneau issu de
  l'élément qui le précédait, retrouvé par nature et libellé, sinon juste avant celui qui le suivait), sans toucher aux autres créneaux ni aux
  horloges déjà dotées d'un créneau Écran ; il convertit aussi un créneau AdBreak de liste principale sans campagne en créneau Écran vers la
  liste insérée à la même minute en gardant son heure et son timing. `--dry-run` pour lire le rapport sans écrire.

## Complément du 2026-10-30 — correspondance configurable, règles par nom par défaut

- **Constat** : l'importateur portait les conventions de la première base reprise : identifiants de dossiers racines → familles
  (`RootKinds`), identifiants des dossiers de rotation « chauds » (`HotMusicFolders`), préfixe des stockages (`Z:\data_mairlist`),
  codes `PUB15` / `PUB45` des listes d'écran. Le logiciel est un produit pour de nombreuses stations : une autre base aurait été mal
  classée sans que rien ne le signale.
- **Décision** : une **correspondance** (`MairListMapping`) remplace ces constantes. Par défaut, tout est **déduit des noms** :
  règles sur le nom des dossiers racines (Musique / Music → musique, Habillage / Jingle → habillage, Pub / Advertising → pub, Voice →
  voice track, Info / News → info, Tapis / Bed → tapis, Flux / Stream → flux, Script / Commande → commande, sinon autre, signalé) et
  des sous-dossiers (Sweeper → sweeper, Top horaire / Station ID → indicatif) ; dossiers de rotation = ceux que tirent les modèles
  musicaux puis les modèles d'heure, dans leur ordre ; préfixe des stockages = dossier commun à tous les stockages ; liste d'écran =
  préfixe `ECRAN` + minute lue dans le nom de la sous-playlist (« H15 », « 14h30 », « :45 »).
- Un **fichier JSON** (`--mapping`, commentaires admis, propriétés inconnues refusées) impose ce qui doit l'être : familles par
  identifiant ou par nom de dossier (`folders`) et de stockage (`storages`), règles supplémentaires (`rootRules`, `subfolderRules`),
  désactivation des règles intégrées (`builtInRules`), dossiers de rotation (`rotationFolders`), préfixe et listes d'écran imposées
  (`screenCodePrefix`, `screens`). Un dossier imposé vaut pour ses sous-dossiers ; ordre de décision : le dossier imposé, la règle de
  sous-dossier, le parent le plus proche, la règle de la racine.
- `--print-mapping` écrit la correspondance déduite d'une base (racines et sous-dossiers qui changent de famille, stockages, rotation,
  écrans), commentée, relisible telle quelle ; la simulation affiche la correspondance appliquée et l'écrit dans le rapport ; un dossier
  racine sans famille reconnue est un avertissement. `--prefix` devient facultatif ; `--screen-prefix` règle le préfixe des écrans.
  `clock screens` utilise la même correspondance et retrouve aussi un écran par la minute d'insertion de sa liste.
- **Conséquence pour une base déjà importée** avec les anciens codes : relancer avec `--screen-prefix PUB` (ou un fichier de
  correspondance qui le fixe, avec les dossiers et la rotation de cette base) pour mettre à jour les mêmes listes au lieu d'en créer
  d'autres.
- Tests : règles par défaut sur une base aux noms anglais, fichier de correspondance (identifiants, noms, règles, rotation, écrans),
  erreurs lisibles, relecture de `--print-mapping`, import complet ; jeu d'essai sans nom de station réelle.
