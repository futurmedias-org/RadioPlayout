# ADR-0006 — Schéma de médiathèque : par station, marqueurs en base, chemins hachés

[English](0006-schema-mediatheque-multi-stations.md) · **Français**

**Statut** : accepté (2026-09-20)

**Décisions** :
- Un `MediaItem` appartient à **une station**. Le même fichier utilisé par deux antennes donne deux
  éléments (cues, catégories, historique et compteurs indépendants). Le dédoublonnage par empreinte de
  contenu (taille + 256 Ko début + 256 Ko fin, SHA-256) se fait donc **dans** une station.
- Les marqueurs sont stockés en deux jeux : `Auto*` (analyse) et manuels (prioritaires). L'effectif est
  calculé par `EffectiveCues()` ; les tags du fichier ne portent jamais de marqueur.
- Le chemin de fichier (jusqu'à 1024 caractères) n'est pas indexable en utf8mb4 sur MariaDB : l'unicité
  porte sur `FilePathHash` (SHA-256 du chemin normalisé, insensible à la casse sous Windows).
- Recherche : colonne `SearchText` normalisée (minuscules, sans accents) avec index **FULLTEXT** MariaDB
  en mode booléen (préfixes) ; repli `LIKE` sur SQLite. Filtres indexés : (station, kind, catégorie),
  artiste, titre, dernière diffusion, date d'ajout, manquant/actif.
- Dossiers virtuels en arbre à chemin matérialisé (`/Musique/Années 80`), liaison N-N avec les éléments.

**Alternatives écartées** : élément global partagé entre stations (mélange des historiques de rotation),
marqueurs dans les tags (fichiers réécrits sur un partage, incompatibles avec plusieurs stations),
colonne JSON pour les cues (non filtrable, migrations opaques).

## Complément du 2026-11-17 — un titre dans plusieurs catégories (contrat 1.33)

**Constat.** Un élément appartient à une seule catégorie (`MediaItems.CategoryId`). Un titre qui doit tourner dans deux couleurs (par exemple
« Courant » et « Danse ») oblige à dupliquer le fichier : deux fiches, deux historiques, deux clés de séparation « piste ». Le même morceau peut
alors passer deux fois en trois heures, une fois par fiche, et les statistiques se partagent entre les deux.

**Décision : une catégorie principale et des catégories secondaires.** Conception écrite avant le code ; les points restés ouverts sont tranchés
du côté le plus prudent et signalés comme tels.

### Modèle, migration, contrat
- `MediaItems.CategoryId` ne change ni de sens ni de place : c'est la **catégorie principale**. Elle range le titre dans la médiathèque, donne
  sa nature au geste « Déplacer », ses **règles de catégorie** (fenêtres de séparation, budget de pénalité, plafond par heure) et le compte des
  plafonds.
- Nouvelle table d'appartenance `MediaItemCategories (MediaItemId, CategoryId, AddedAt)`, clé (élément, catégorie), index sur la catégorie,
  clés étrangères en cascade vers `MediaItems` et `Categories` (la cascade ne sert qu'à la suppression d'une station entière : voir plus bas).
  Une ligne n'est jamais la catégorie principale de l'élément : tout geste qui fait d'une catégorie secondaire la principale retire la ligne.
- Migration EF `MediaItemCategories` (création de la table seule, aucune donnée touchée : sans ligne, tout se comporte comme avant) et
  complément SQLite `SqliteCreateMediaItemCategories` (une base SQLite existante reçoit la table au démarrage ; même texte que `EnsureCreated`,
  vérifié par test). **Déploiement avec migration.**
- Contrat **1.33** (numéro provisoire, renuméroté à la fusion ; seuil unique `MediaCategoryRules.FirstContractMinor`) : `MediaItemDto` et
  `MediaDetailDto.SecondaryCategoryIds` ; `MediaQueryDto.IncludeSecondary` (paramètre `secondary=true` de `GET S/media/page`) ;
  `MediaTreeNodeDto.SecondaryCount` ; `POST S/media/categories` (`MediaCategoryMembershipRequest` : ajouter aussi, ou retirer, sans déplacer ;
  droit `mediatheque.classer`, comme ranger ; audit `media.categories`) ; `MediaMoveUndoDto.SecondaryCategoryId` / `WasSecondary`.
- **Nature** : un élément n'entre dans une catégorie secondaire que si un déplacement vers elle ne changerait pas sa nature, entre natures
  comparables (`MediaCategoryRules.CanAlsoBelong`) : un titre de musique n'entre pas dans des jingles ; un flux, une commande, un voice track ou
  un montage d'extraits n'entrent dans aucune catégorie secondaire. Un élément sans catégorie principale n'en reçoit pas (« rangez-le d'abord »).
  Refus nommés, élément par élément ; rien n'est écrit pour eux.

### Générateur
- **Sources** : `MediaCatalog.Matches` retient un titre si sa catégorie principale **ou** une de ses catégories secondaires est dans la source,
  sous-catégories comprises (une source « Classiques » tire un titre secondaire de « Classiques 80 »). Les autres filtres de la source (années,
  énergie, genre, humeur, dossier) s'appliquent comme avant. Un titre sans catégorie secondaire passe par le seul test d'avant.
- **Rotation et séparations** : un titre reste **un seul candidat** (`Candidate`), avec une seule dernière référence (`LastRef`) et ses clés
  piste, titre, artiste, album. Les séparations se calculent sur le titre, jamais par catégorie : un passage tiré par « Courant » tient le
  même titre hors de « Danse » pendant la fenêtre. L'ordre « le moins récemment diffusé d'abord » est commun aux deux catégories.
- **Règles de catégorie** (fenêtres, budget, plafond par heure) : celles de la **catégorie principale**, où que le titre soit tiré. Le plafond
  par heure compte les titres par catégorie principale (`PlannedEntry.CategoryId` inchangé). *Question ouverte, réponse prudente* : un titre
  rangé dans « Courant » et tiré par « Danse » ne compte pas dans le plafond de « Danse » et ne prend pas ses fenêtres. C'est la seule lecture
  où les règles d'un titre ne dépendent pas de la source qui l'a tiré, donc où aucun tirage ne le fait revenir plus tôt ; si l'exploitation
  veut l'inverse, il faudra une règle explicite et ses tests, pas un effet de bord.
- **`NoCandidate`, source vide** : `PoolSize` et les phrases comptent les titres secondaires ; une catégorie qui ne contient que des titres
  secondaires n'est pas « vide ». Rien d'autre ne change dans les conflits.
- **`PickSource`** et les lignes de log ne changent pas ; la ligne garde la catégorie principale du titre, `SourceLabel` dit toujours le créneau.
- **Identité stricte** : sans ligne `MediaItemCategories`, le catalogue, l'ordre des candidats, les tirages et le log sont ceux d'avant. Vérifié
  par une empreinte SHA-256 d'un log de 24 h (horloge qui tire dans chaque catégorie et une sous-catégorie, règles de catégorie, plafonds, heure
  souple, graine 5) calculée sur `main` (1b7e135) **avant** la fonctionnalité et épinglée dans `MultiCategoryGenerationTests` ; même empreinte
  quand des titres reçoivent une catégorie secondaire qu'aucune source ne tire. Performance : une requête de plus au chargement du contexte
  (`MediaItemCategories` de la station), un test de tableau vide par candidat ; le test des 20 000 titres reste sous sa limite.
- Rejeu sur le vrai moteur en temps simulé (`AirSimulation`) de six heures où des titres ont des catégories secondaires : pas de silence, tops à
  l'heure, aucun titre rejoué avant la séparation du titre sans que sa ligne le dise.

### Hors génération
- **« Régénérer la suite »** et **remplacement d'une ligne d'un élément supprimé** : quand le créneau d'origine est perdu, la source de repli
  reste la catégorie principale de l'ancienne ligne (comportement d'avant). Le tirage passe par le catalogue : il voit aussi les titres
  secondaires de cette catégorie.
- **Bouche-trou et secours** (`AirFillService`) : une source de catégories retient aussi les titres secondaires, **sauf si leur catégorie
  principale est hors antenne** (« > », « Z_ ») et n'est pas choisie explicitement : un titre rangé à l'écart n'en ressort pas parce qu'on l'a
  ajouté ailleurs (réponse prudente). « Toute la musique » et la « musique de l'heure » restent calculées sur la catégorie principale.
- **Action « Insérer depuis une source »** : la catégorie tire aussi ses titres secondaires (même ordre, moins récemment diffusé d'abord).

### Contrôles de référence
- **Suppression d'une catégorie** : refusée tant qu'elle porte des titres en catégorie secondaire (« La catégorie X porte encore N élément(s) en
  catégorie secondaire : retirez-les d'abord de cette catégorie. »), comme pour ses titres rangés. Réponse prudente : retirer en silence des
  titres d'une rotation n'est pas un effet de bord acceptable.
- **Suppression d'un élément** : ses lignes partent avec lui (`MediaDeletionService`, explicitement, comme ses dossiers), et à la suppression
  d'une station (`StationAdminService`).
- **Suppression d'un dossier virtuel** : sans rapport, rien ne change.
- **Changement de nature d'une catégorie** (administration) : les appartenances déjà posées restent ; le tirage ne regarde pas la nature.

### Déplacer, importer, CLI, exports
- **Déplacer** (`POST S/media/move`) vers une catégorie secondaire en fait la principale et retire la ligne ; l'annulation la rend
  (`WasSecondary`). Une annulation renvoyée par un poste plus ancien (sans ces champs) remet les catégories principales seulement. La question
  « n'aurait plus rien à tirer » compte les titres secondaires. Même règle (la ligne part) pour la fiche (`PUT`), l'ajout d'un fichier relié à
  une fiche existante et le classement en lot.
- **Import mAirList** : inchangé. Un item dans plusieurs dossiers reçoit toujours une seule catégorie (le premier dossier de rotation) et un
  avertissement. *Réponse prudente* : créer d'office des catégories secondaires changerait ce que tire chaque catégorie d'une station déjà
  importée au moment d'une ré-importation ; l'exploitant les ajoute depuis le poste (l'avertissement le dit). Une ré-importation garde les
  catégories secondaires posées depuis le poste et retire seulement celle qui redevient la principale.
- **Administration web** (elle montre et change la catégorie principale),
  **CLI**, **exports**, **statistiques et relevés** (as-run, droits, audit des heures) : ils lisent la
  catégorie principale, comme avant ; les relevés de diffusion ne portent pas de catégorie. Le passage d'un titre tiré par sa catégorie
  secondaire est un passage du titre, compté une fois.

### Postes plus anciens
- Un poste 1.30 ne demande pas `secondary=true` : ses pages de catégorie, ses compteurs et sa fiche ne montrent que la catégorie principale.
- Son `PUT S/media/{id}` ne porte pas de catégories secondaires et **ne les touche jamais** (la route ne les lit pas) ; seule celle qui devient
  principale disparaît.
- Un poste 1.33 face à un serveur plus ancien n'offre aucun des gestes (contrat sous `FirstContractMinor`) et la fiche ne liste que la
  catégorie principale.

### Complément du 2026-11-17 (relecture indépendante) : nature, annulation, ajout simultané, retour arrière
- **Nature changée** : quand un geste change la nature d'un titre (déplacement vers une catégorie d'une autre nature, fiche, classement en lot avec
  alignement, ajout d'un fichier relié à une fiche existante), ses catégories secondaires que la nouvelle nature n'admet plus
  (`MediaCategoryRules.CanAlsoBelong`) sont retirées dans la même opération : un titre devenu jingle ne reste pas dans « Danse », qu'un créneau de
  musique tirerait. Le résultat le dit (`MediaMoveResultDto.SecondaryRemoved`, troisième nombre d'`AssignCategoryAsync`, fiche rendue sans elles) ;
  l'annulation d'un déplacement ne les rend pas.
- **Annulation d'un déplacement** : la catégorie principale remise est retirée des catégories secondaires du titre (un autre poste a pu l'y ajouter
  entre-temps) : jamais la même catégorie en principale et en secondaire.
- **Ajout simultané du même couple** par deux postes : la violation de clé est attendue et absorbée (reprise ligne par ligne, sans les lignes déjà
  là) ; le geste reste idempotent, jamais une erreur 500. `MediaCategoryMembershipResultDto.ChangedIds` nomme les éléments entrés (ou sortis) par
  la demande : le poste n'annule que ceux-là.
- **Compteurs de l'arbre** : regroupés en base par couple (catégorie secondaire, catégorie principale) ; seuls les titres qui ont plusieurs
  catégories secondaires sont lus ligne à ligne, pour ne compter qu'une fois un titre présent dans deux sous-catégories d'une même famille.
- **Poste 1.30 qui annule un déplacement vers une catégorie secondaire** : il renvoie l'annulation sans `WasSecondary` ; le titre retrouve sa
  catégorie principale, mais la catégorie secondaire devenue principale par le déplacement est perdue, sans avertissement (un poste 1.33 la rend).
  Écrit dans la documentation d'exploitation (GitBook, médiathèque).
- **Retour arrière vers un serveur sans la fonctionnalité** (1b7e135 ou plus ancien, même base) : la migration n'est pas défaite, la table
  `MediaItemCategories` reste mais n'est plus lue. Les titres ne sont plus tirés que par leur catégorie principale ; une catégorie qui ne tirait que
  des titres secondaires devient vide pour le générateur (conflits « source vide » aux prochaines générations, bouche-trous et secours qui
  passent à la source suivante). Un retour en avant retrouve les appartenances telles qu'elles étaient. Avant un retour arrière, vérifier les
  horloges qui tirent dans de telles catégories (compteur « + n » de l'arbre sans titre rangé).

### Complément du 2026-11-17 (deuxième relecture) : annulation, ré-import, ajout simultané
- L'**annulation d'un déplacement** applique la même règle de nature : un titre redevenu musique quitte la catégorie de jingles qu'un autre poste
  lui avait donnée entre-temps (`MediaMoveResultDto.SecondaryRemoved` de l'annulation).
- Une **ré-importation mAirList** qui change la nature d'une fiche retire ses catégories secondaires d'une autre nature (compteur
  « categories secondaires retirees (nature) » et avertissement du rapport).
- **Ajout simultané** : le lot repart d'un point de sauvegarde ; une ligne trouvée déjà là (écrite par l'autre poste) n'est comptée ni dans
  `changed` ni dans `changedIds` (elle compte dans `unchanged`), et une annulation ne la retire pas.
