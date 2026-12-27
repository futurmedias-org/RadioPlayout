# ADR-0035 — Médiathèque « vraie base » : ajout de fichiers depuis le poste et corbeille

[English](0035-mediatheque-ajout-depuis-le-poste.md) · **Français**

**Date** : 2026-09-23 · **Statut** : accepté · **Origine** : l'exploitant, en télécommande sur le serveur d'essai : « il faut que la médiathèque devienne
une vraie base comme mAirList, pouvoir rajouter des choses depuis le client vers le serveur ».

## Contexte
Jusqu'ici la médiathèque ne se remplissait que côté serveur (scan des racines, migration mAirList, ligne de commande). Chez mAirList, la
base est alimentée depuis le poste : on glisse des fichiers dans le navigateur, ils sont copiés dans le stockage et la fiche apparaît avec
ses marqueurs ; on jette dans une corbeille sans perdre l'historique. Le serveur détient seul les fichiers (ADR-0002) et l'antenne : le poste
ne peut pas écrire dans le stockage, il doit passer par l'API.

## Décision
- **Contrat** (`Radio.Contracts`, figé avant l'implémentation pour travailler serveur et client en parallèle) : `MediaUploadRequest(CategoryId,
  FileName, Length, KeepFileTags, Title, Artist)`, `MediaUploadResultDto(Item, Created, StoredPath, Warning)` ; `IMediaStore` gagne `CanUpload`,
  `UploadAsync(chemin local, requête, progression)`, `TrashAsync`, `RestoreAsync` avec des implémentations par défaut (magasins de démonstration
  et doubles de test inchangés). HTTP : `POST /media/upload?…` avec **le fichier brut en corps** (`application/octet-stream`, pas de formulaire
  multipart : simple à diffuser en flux des deux côtés, progression exacte, aucune mise en mémoire), `DELETE /media/{id}` = corbeille,
  `POST /media/{id}/restore` ; rôle **Programmer** ; filtre `trash` de la page média.
- **Serveur** (`MediaUploadService`) : le fichier est écrit en flux dans `<racine>/.upload-<guid>.part` puis renommé ; la racine est **celle de la
  catégorie** (catégorie par défaut de la racine), sinon une racine de la même famille, sinon la première racine active — un stockage plat par
  famille comme les « storages » mAirList, la catégorie restant une notion de base et non de dossier. Nom assaini, collisions suffixées,
  extensions limitées à celles du scan, limite 4 Gio, taille annoncée vérifiée, rien ne reste sur disque en cas d'échec. La fiche passe par le
  chemin « un seul fichier » du scanner (tags, empreinte, sonie, marqueurs automatiques, forme d'onde) : **complète tout de suite**, sans attendre
  un scan. `KeepFileTags=false` applique le titre et l'artiste saisis ; le commentaire trace « Ajouté depuis le poste par *compte* le *date* ».
  **Doublon de contenu** (même empreinte) : la copie est supprimée et la fiche existante revient (`Created=false`, avertissement) ; un contenu dont
  la fiche était « fichier manquant » est **relié** à cette fiche (historique, passages, marqueurs manuels conservés). Audit `media.upload`,
  `media.trash`, `media.restore` ; CLI `media trash|restore`.
- **Corbeille** = `IsEnabled=false`, fichier conservé : hors des pages, de l'arbre et de la recherche par défaut, **jamais tirée** par le générateur
  ni par `InsertFromSource` / le remplissage de secours (vérifié, test), visible seulement sous le filtre `trash` (nœud « Corbeille »). Pas de
  suppression physique depuis le poste : elle reste une opération d'administration serveur.
- **Client** (`MediaBrowserViewModel`, bande IMPORTS) : AJOUTER DES FICHIERS… (Ctrl+Maj+A), AJOUTER UN DOSSIER… (récursif, extensions audio),
  glisser-déposer depuis l'Explorateur sur la liste (catégorie sélectionnée) ou sur une catégorie de l'arbre ; file d'envoi dans le view-model,
  **deux transferts à la fois** dans l'ordre d'arrivée, état écrit par ligne (EN ATTENTE / ENVOI n % / ANALYSE / AJOUTÉ / DOUBLON / ANNULÉ /
  ERREUR + message du serveur), Annuler par ligne, Tout annuler, Effacer les terminés, « Garder les tags du fichier » ; la ligne ajoutée entre dans
  la liste à sa place de tri, devient courante et est amenée à l'écran, les compteurs de l'arbre suivent. Corbeille par clic droit ou Suppr
  (confirmation), **Ctrl+Z restaure** la dernière mise à la corbeille, filtre Corbeille avec lignes grisées et Restaurer, bouton dans la fiche.
  Tout est grisé avec la raison en infobulle quand le magasin ne reçoit pas de fichiers (rôle insuffisant, démonstration). Envoi sur un second
  `HttpClient` sans délai global (un WAV d'émission dépasse les 15 s des appels ordinaires).
- **Surveillance** : `ScanFileAsync` ne relit plus un fichier connu, inchangé et analysé : `scan --watch` sur la même racine n'écrase pas le titre,
  l'artiste et le commentaire posés depuis le poste.
- **Installation** : le service `radio` doit écrire dans les racines (`chown -R radio:radio /srv/audio`, dossiers en setgid 2775 ; fait sur le
  serveur d'essai le 2026-09-22) ; en Docker Compose, monter la médiathèque en écriture pour les stations qui reçoivent des fichiers.

## Écarté
- **Multipart / formulaire** : mise en mémoire ou sur disque intermédiaire, antiforgery à désactiver, progression approximative ; le corps brut
  suffit et reste lisible en `curl`.
- **Un dossier par catégorie sur le disque** : la catégorie change sans déplacer le fichier (comme mAirList) ; le stockage reste plat par famille.
- **Suppression physique depuis le poste** : irréversible et sans valeur pour l'antenne ; la corbeille conserve historique et passages.
- **Partage réseau écrit directement par le poste** : contourne l'API, l'analyse et l'audit ; le poste ne voit pas le stockage du serveur.

## Conséquences
- `MediaUploadService`, `ApiClient.PostStreamAsync`, `ApiMediaStore` (progression, `CanUpload` = rôle ≥ Programmer), nœud « Corbeille » de l'arbre,
  `MediaImportTests` (client, 17 cas), `MediaUploadTests` + API de bout en bout (serveur, 11 cas, 403 pour un animateur).
- Course résiduelle documentée : un `scan --watch` dans un autre processus qui relit le fichier pendant l'analyse de l'ajout (dernière écriture
  gagne) ; `run` ne lance pas de surveillance, donc sans effet sur le serveur d'essai.
- Tests client 245 → 262 ; serveur 119 → 130.

## Complément du 2026-11-05 — ranger sans bouger les fichiers, trier les dossiers (demande de l'exploitant : « mieux trier les dossiers dans la médiathèque et aussi pouvoir déplacer des éléments entre dossiers »)

**Trier** (au poste, `CategoryOrder` ; raisons dans ce même complément du poste). À chaque niveau de l'arbre : les noms numérotés par valeur, puis les noms par ordre alphabétique (casse et accents ignorés), enfin ce qu'un signe en tête met à part (`_`, `>`). Le serveur ne change rien à ce qu'il rend : `SortOrder` reste l'ordre de ses listes.

**Déplacer** (contrat 1.19). Rien n'existait pour le faire en lot : `PUT /api/media/{id}` est une fiche à la fois, `AssignCategoryAsync` enregistre par paquets sans transaction et n'annule rien. D'où `POST S/media/move` et `POST S/media/move/undo`.
- **Une catégorie est unique** : déplacer = changer `MediaItems.CategoryId`. **Un dossier virtuel est une appartenance** : déplacer d'un dossier à l'autre = sortir de l'origine et entrer dans la cible ; depuis une catégorie = entrer seulement. La catégorie et les dossiers se changent indépendamment (déposer sur une catégorie depuis un dossier laisse l'élément dans le dossier).
- **Le fichier ne bouge jamais** : c'est un classement. Le scan ne fixe la catégorie et la nature que d'un élément nouveau (`MediaScanner`, vérifié par test : scan sans changement, fichier modifié, surveillance).
- **Rotation** : les lignes d'une heure générée portent leur élément ; rien ne les relit à partir de la catégorie. Seule la prochaine génération tire autrement ; les lignes déjà dans la playlist restent (vérifié par test). Le poste le dit au moment du geste, en une phrase.
- **Confirmation seulement si elle se justifie**. Changer un titre de catégorie est le geste courant d'un programmateur, et presque toutes les catégories musicales servent à une horloge : demander à chaque fois rendrait le geste pénible pour rien. Le serveur ne demande donc que dans deux cas : 50 éléments ou plus quand la rotation est touchée, ou une source d'horloge ou de séquence qui n'aurait plus rien à tirer (sous-catégories comptées, comme le tirage). La règle vit côté serveur : première réponse `applied: false` avec la question, sans rien écrire ; un geste courant reste un seul appel.
- **Nature** : elle suit la catégorie entre natures comparables, comme à l'ajout d'un fichier (`MediaMoveRules.KindAfterMove`). Jamais pour un voice track, un flux, une commande ou un montage d'extraits : un fichier de musique déposé par mégarde dans une catégorie de commandes ne doit pas devenir une liste d'actions. Une catégorie de nature « autre » ne change rien ; dans l'habillage, jingle, identifiant et sweeper restent ce qu'ils sont.
- **Un seul appel, une transaction, une version** : `ExecuteUpdate` par paquets de 1 000 identifiants dans une transaction sous la stratégie de reprise de MariaDB, `SyncBatch` autour, audit en une ligne (`media.move`).
- **Annuler** : le serveur rend `undo`, l'état exact d'avant (catégorie et nature élément par élément, ceux réellement entrés et sortis des dossiers) ; le poste le renvoie tel quel. Un élément déjà dans le dossier cible n'en ressort pas à l'annulation.
- **Créer et supprimer un dossier** (`POST` et `DELETE S/media/folders`). Rien ne permettait d'en créer (ni API, ni ligne de commande, ni administration, ni migration) : déposer sur un dossier serait resté sans objet. Pas de renommage pour l'instant.

**Écarté** : un appel par élément (500 versions, 500 lignes d'audit, moitié faite en cas de panne) ; déplacer le fichier sur le disque (la catégorie est une notion de base, voir plus haut) ; une confirmation décidée par le poste (il ne voit pas les horloges).

## Complément du 2026-11-07 — plus de corbeille : supprimer, c'est supprimer (demande de l'exploitant : « Retire le principe de la corbeille, quand on supprime, ça suppr one shot »)

**Contexte.** La corbeille n'était qu'une fiche désactivée (`IsEnabled = false`, fichier gardé). C'est aussi l'état « hors diffusion » que posent la migration mAirList (commandes et flux non convertibles) : en base, rien ne distingue une fiche jetée d'une fiche mise de côté exprès.

**Un geste, la fiche et le fichier** (contrat 1.24, `POST S/media/delete`, `MediaDeletionService` partagé par l'API et la ligne de commande).
- **Aperçu, puis confirmation.** Sans `confirmed`, le serveur n'écrit rien et rend ce qui se passera : la question (« Supprimer « Artiste — Titre » ? », « Supprimer ces 12 éléments ? »), le détail (définitif, historique gardé, lignes des heures à venir, fichiers gardés, refus), les refus élément par élément. Le poste pose cette question en rouge (« Supprimer définitivement » / « Annuler », focus sur « Annuler »), puis renvoie la même demande confirmée, sans les refusés. Un seul appel pour N éléments (10 000 au plus), une transaction, une version `media`.
- **Le fichier part avec la fiche** : sinon le scan suivant la recréerait. Exceptions, fiche supprimée et fichier gardé, dit dans la réponse et l'audit : une fiche d'une autre station lit le même fichier (même `FilePathHash`) ; le fichier est hors des racines de scan et du dossier des voice tracks (le serveur n'efface jamais ailleurs, et aucun scan ne le reprendra) ; le fichier est déjà absent (une suppression nettoie aussi les « fichiers manquants ») ; un flux, une commande ou des extraits à venir n'ont pas de fichier.
- **Fichier impossible à effacer (droits, volume en lecture seule, fichier ouvert) : refus, rien n'est supprimé**, la raison est donnée. Une fiche sans son fichier serait recréée au scan suivant ; une fiche à moitié supprimée serait pire que pas du tout. Ordre : le fichier est d'abord renommé à l'écart dans son dossier (`.<nom>.<guid>.suppression`, extension que le scan ignore) — c'est le test des droits ; la base ensuite, en une transaction ; si elle échoue, le fichier reprend sa place ; il n'est effacé qu'après la validation. S'il résiste alors (cas rare), la fiche est supprimée et le fichier reste à l'écart, signalé (`SetAside`) : à effacer à la main.
- **Refus nommés, l'élément reste intact** : à l'antenne, chargé dans un deck, à venir dans la playlist d'antenne, voix posée comprise (playlist en mémoire de ce processus, et lignes en base pour une antenne tenue ailleurs) ; élément fixe d'une horloge (`ClockSlots.MediaItemId`) : vider le créneau changerait en silence chaque heure générée, on change l'horloge d'abord ; **spot d'une campagne** : refus, même pour une campagne terminée — la clé étrangère supprimerait en cascade la campagne, ses réservations et sa preuve de passage ; supprimer la campagne d'abord est un geste explicite, dans son éditeur ; sur le cartwall de la station (page et touche nommées) ; inséré par un événement, un déclencheur ou une liste d'actions (attribut `mediaItemId`). La transaction revérifie les campagnes : jamais de cascade silencieuse, même si une campagne apparaît entre l'aperçu et la confirmation.
- **Heures planifiées à venir** (`SchedulingService.ReplaceDeletedItemsAsync`, appelée après la suppression : le catalogue ne connaît plus l'élément, aucun tirage ne peut le reprendre) : de l'heure en cours aux suivantes, jamais une heure chargée dans la playlist ni une heure passée. Une ligne d'un créneau de l'horloge est **remplacée par un nouveau tirage** (source du créneau titre ou remplissage, sinon la catégorie de l'élément supprimé, règles de rotation respectées, comme « Remplacer ») ; une ligne sans tirage possible (ajoutée à la main, importée, voix libre, aucun remplaçant) est **retirée**, son heure fixe passe à la suivante, comme « Retirer » ; un emplacement voice track rempli redevient « à enregistrer » ; une voix posée est retirée de sa ligne. Les lignes d'un écran intégré suivent leur écran. Chaque heure touchée passe « modifiée à la main » (version, auteur, poste : ADR-0031). Une heure qui n'a pas pu être reprise est nommée dans la réponse, à regénérer.
- **Autour de la fiche** : une copie du même enregistrement (doublon de contenu, autre fichier) devient l'original, comme après un nouveau scan, et la réponse le dit ; appartenance aux dossiers virtuels supprimée avec la fiche.
- **Historique** : l'as-run n'est jamais supprimé ; titre et artiste y étaient déjà recopiés. Les relevés SACEM, SABAM, SUISA lisaient l'auteur, le compositeur, l'éditeur, le label, l'ISRC et la durée sur la fiche : ils sont désormais recopiés sur les lignes d'as-run de l'élément au moment de la suppression (colonnes facultatives, migration `AsRunRightsSnapshot`), et les relevés lisent la fiche, sinon cette copie. L'onglet Historique d'une fiche disparaît avec elle ; la playlist et les heures déjà passées gardent leurs lignes figées.
- **Audit** : une ligne `media.delete` par élément supprimé (numéro, artiste, titre, chemin, sort du fichier) et par refus, écrite dans la même transaction que la suppression, quel que soit le chemin (poste, ligne de commande) ; l'aperçu n'écrit rien.

**Les postes plus anciens, et les serveurs plus anciens.** `DELETE S/media/{id}` et `POST …/restore` ne changent pas : un poste de moins de 1.24 garde sa corbeille réversible, jamais une suppression qu'il n'a pas confirmée comme définitive. Une route nouvelle plutôt que l'en-tête `X-Radio-Contract` : un client qui annonce 1.24 sans connaître le geste (script, poste mal construit) supprimerait pour de bon. Un poste 1.24 face à un serveur 1.23 n'appelle jamais la route : « Supprimer… » devient « Mettre hors diffusion… », question normale qui dit que le fichier est gardé et que le serveur est à mettre à jour.

**Ce que devient la corbeille existante.** Aucune migration ne supprime quoi que ce soit : une suppression se confirme toujours par un humain, et la base ne distingue pas une fiche jetée d'une fiche mise hors diffusion exprès. Ces fiches sont **hors diffusion** (jamais tirées ni diffusées, comme avant) :
- au poste, le filtre rapide « Hors diffusion (N) », à la place de « Corbeille », **ne se montre que s'il en reste** (ou tant qu'il est choisi) ; lignes grisées, pastille HORS DIFFUSION, « Remettre en diffusion » et « Supprimer… » (même aperçu, même question) ; le nœud « Hors diffusion » des états quitte l'arbre, le filtre le remplace ;
- en ligne de commande, `media restore` et `media delete`  ;
- les postes pas encore mis à jour continuent d'y mettre des fiches : elles apparaissent sous le même filtre.

**Poste.** Suppr, clic droit et bouton de la colonne de droite « Supprimer… » (ou « Mettre hors diffusion… » face à un serveur ancien), dans toutes les vues ; la fiche porte « Supprimer… » (bouton rouge) et, si elle est hors diffusion, « Remettre en diffusion » ; supprimée depuis la fiche, la fiche se ferme et la ligne quitte la liste. Rien d'autre ne se défait : Ctrl+Z n'annule plus que le dernier déplacement. Un refus du serveur s'écrit dans la barre d'état, sans question (« « Artiste — Titre » est à l'antenne : attendez la fin de sa diffusion »). Droit `mediatheque.supprimer`, renommé « Supprimer des sons ».

**Ligne de commande** : `media delete <station> <id>… [--confirm]` (sans `--confirm`, l'aperçu seul), `media restore <station> <id>` ; `media trash` dit qu'il n'existe plus. **Administration web** : elle n'a pas de liste d'éléments, rien n'y est ajouté ; ses messages disent « supprimez-les » au lieu de « mettez-les à la corbeille ».

**Écarté.**
- Garder une corbeille sous un autre nom, ou une suppression différée (purge après N jours) : la demande est un geste unique et définitif.
- Supprimer la fiche et garder le fichier : le scan suivant la recréerait.
- Supprimer par une migration les fiches de l'ancienne corbeille : on ne les distingue pas des fiches hors diffusion voulues, et rien ne se supprime sans confirmation.
- Une confirmation qui liste les campagnes puis les supprime : une campagne est un engagement commercial avec sa preuve de passage, sa suppression a son propre éditeur.
- Vider les créneaux d'horloge ou les carts qui citent l'élément : chaque heure générée, ou la régie, changerait sans que personne ne l'ait vu.
- Retirer toutes les lignes des heures à venir au lieu de tirer à nouveau : l'heure resterait courte, en conflit, jusqu'à une regénération.
- Un index sur `AsRun.MediaItemId` : sa création sur une table de plusieurs millions de lignes dépasserait le délai de 60 s de la migration au démarrage ; les lignes d'un élément se lisent par paquets de 1 000 éléments.

**Conséquences.** Contrat 1.24 côté serveur et côté poste. `MediaDeletionTests` (serveur : aperçu sans écriture, fiche et fichier supprimés avec l'audit, fichier partagé, absent, hors médiathèque ou sans fichier, copie d'un doublon promue, refus antenne / deck / playlist / voix posée, horloge, campagne, cart, événement, fichier verrouillé, heures à venir remplacées ou retirées, heure chargée intacte, as-run et relevés gardés), API de bout en bout (droit, aperçu, 404 après suppression, poste 1.23 qui ne fait que mettre hors diffusion). Poste : `LibraryDeleteTests` (headless, question en rouge avec les mots du serveur, ligne supprimée, Ctrl+Z sans effet, refus sans question, plus de filtre « Corbeille », filtre « Hors diffusion » tant qu'il en reste, fiche qui supprime et se ferme ; captures `mediatheque-supprimer-1600x900` et `mediatheque-hors-diffusion-1600x900`), `MediaImportTests`. Déployer le serveur applique la migration `AsRunRightsSnapshot` (six colonnes facultatives) et amène le poste 1.24 (ADR-0055).

## Complément du 2026-11-17 — ajouter aussi à une catégorie (contrat 1.33)

Ranger ne déplace plus seulement : « Ajouter aussi à… » met un titre dans une catégorie secondaire sans toucher à sa catégorie principale ni à
son fichier, « Retirer de cette catégorie » l'en sort (`POST S/media/categories`, droit `mediatheque.classer`). Déplacer un titre vers une de ses
catégories secondaires en fait la principale ; l'annulation la rend. Modèle, générateur et compatibilité : complément du même jour d'ADR-0006.

## Complément du 2026-12-01 — déplacer un dossier virtuel (contrat 1.36)

On créait et supprimait un dossier, sans pouvoir le déplacer. `POST S/media/folders/{id}/move` (`VirtualFolderMoveRequest` : `ParentId`,
`null` = racine ; droit `mediatheque.classer` ; audit `folder.move` avec l'ancien chemin, la destination et le nouveau chemin) change le parent
d'un dossier dans `MediaAdminService.MoveFolderAsync`. Le dossier emporte ses sous-dossiers et ses éléments (les appartenances ne bougent pas) ;
les chemins matérialisés de tout le sous-arbre sont réécrits dans la même sauvegarde, et la version de synchronisation `media` suit (les autres
postes relisent l'arbre). Les horloges et séquences désignent un dossier par son identifiant : elles tirent dans le même dossier, sous-arbre
compris, après le déplacement.

Refus : un dossier ne va ni dans lui-même ni dans un de ses sous-dossiers (409, `VirtualFolderMoveRules.IsInsideItself`, règle partagée avec le
poste qui grise la destination) ; nom déjà pris dans le dossier d'arrivée, casse ignorée comme à la création (409) ; parent inconnu ou d'une
autre station (400) ; dossier inconnu (404 **écrit**, à distinguer du 404 sans corps d'une route absente). Déjà à cette place : rendu tel quel.
Compatibilité : un poste plus ancien n'appelle pas la route ; un poste 1.36 face à un serveur plus ancien ne propose pas le geste
(`VirtualFolderMoveRules.FirstContractMinor`). Tests : `MediaMoveTests` (service), `MediaMoveApiTests` (Kestrel, droits, audit).

**Correction du même jour (relecture indépendante).**
- *Concurrence* : lecture, contrôles et écriture se font dans une transaction qui prend d'abord le verrou des dossiers de la station (`UPDATE`
  sans effet de ses dossiers : verrou des lignes sous MariaDB ; sous SQLite, la transaction immédiate prend déjà le verrou d'écriture). Deux
  déplacements croisés A→B et B→A lus en même temps faisaient une boucle de parents (A et B disparaissaient de l'arbre) ; le second relit
  désormais après le premier et reçoit 409. La création prend le même verrou.
- *Sous-arbre* : il se suit par `ParentId`, plus par préfixe de chemin, et les chemins de tout le sous-arbre sont recalculés depuis le dossier
  déplacé (un chemin périmé est réparé). C'est important pour l'antenne : le catalogue du générateur et les actions prennent le sous-arbre
  d'un dossier par préfixe de chemin.
- *Ce que tirent les horloges et séquences* : la phrase « elles tirent dans le même dossier » ci-dessus ne valait que pour les sources qui
  désignent le dossier déplacé ou un de ses sous-dossiers. Une source qui désigne un **ancien ou un nouveau dossier ancêtre** prend son sous-arbre,
  donc perd ou gagne les éléments du dossier déplacé. Le déplacement pose alors une question avant d'écrire (`VirtualFolderMoveRequest.Confirmed`,
  `VirtualFolderMoveResultDto.ConfirmQuestion` / `ConfirmDetail`, comme le rangement d'éléments) : seulement si le dossier contient des
  éléments diffusables et qu'une horloge (cas des créneaux Condition compris) ou une séquence tire dans un de ces ancêtres.
- *Écriture refusée par la base* (index unique `(StationId, Path)` selon la collation de MariaDB, qui confond « Ete » et « Été » ; parent supprimé
  entre-temps) : 409 avec une phrase (`MediaAdminService.FolderWriteRefused`) et l'audit d'échec, au lieu d'un 500 sans corps. Même chose pour la création.
- *Seconde relecture* : un ancêtre commun à l'ancienne et à la nouvelle place (déplacement entre deux frères) garde tout son sous-arbre : il ne
  compte plus pour la question. Le verrou est protégé par un test MariaDB (`FolderMoveMariaDbTests`, ignoré sans MariaDB), car sous SQLite la
  transaction immédiate suffit à tout sérialiser et aucun test SQLite ne verrait son retrait.

## Complément du 2026-11-07 — bande AJOUTS : la barre de progression ne barre plus la taille ni l'état (défaut vu sur un poste)

Sur une capture de l'exploitant, un trait bleu barrait « 5,9 Mo » et la pastille « AJOUTÉ » de chaque ligne. Cause : le thème donne 200 px de largeur minimale à une barre de progression horizontale ; dans sa colonne de 110 px, elle débordait de 45 px de chaque côté, sur la taille et sur l'état, à 1280 comme à 1600 px.
- **La barre a sa place et rien qu'elle** : largeur minimale remise à zéro, elle tient dans sa colonne. Elle ne se montre que **pendant l'envoi et l'analyse** : en attente, la pastille « EN ATTENTE » suffit ; une ligne terminée (ajouté, doublon, annulé, erreur) n'a plus de progression à montrer. La colonne garde sa largeur, vide ou non.
- **Les lignes restent alignées** : la colonne du bouton d'annulation a une largeur fixe ; elle se repliait sur une ligne terminée, dont la taille et l'état glissaient alors de 28 px vers la droite.
- **Le nom s'abrège avant la taille** : nom et catégorie forment une seule ligne de texte, abrégée (« … ») au lieu de passer sous la taille ; le nom entier est dans l'infobulle. De même, le résumé de l'en-tête (« 2 en cours · 1 en attente · … ») s'abrège avant les boutons, où il passait dessous à 1280 px quand tous les états se côtoient.
- **Vérifié** : `ImportsBandLayoutTests` (headless, 1280 × 720 et 1600 × 900, les sept états, un nom court et un nom démesuré) compare les rectangles de la barre, de la taille, de l'état et du nom dans chaque ligne, l'alignement d'une ligne à l'autre et l'en-tête ; captures `mediatheque-ajouts-etats-*`. Avant le correctif, la barre mesurait 200 px et chevauchait la taille.

## Complément du 2026-11-08 — créer et supprimer une catégorie depuis le poste (« Permettre la gestion des catégories sur le logiciel : Création / Suppression »)

**Contexte.** Une catégorie ne se créait que par l'administration web, ou la ligne de commande ; aucune ne se supprimait par l'API. Une station qui démarre sur le poste range pourtant au fil de l'eau : il lui faut une catégorie de plus, ou le ménage d'une catégorie restée vide.

**Décision** (contrat 1.25).
- **Créer** : `POST S/categories` (contrat 1.14, inchangé). Le poste ouvre « Nouvelle catégorie » : code, nom (le code s'il est vide), nature (celle de la catégorie choisie dans l'arbre, sinon musique), couleur facultative (palette neutre d'un clic, ou `#RRGGBB`). Toujours **à la racine** : `CategoryCreateRequest` n'a pas de parent, et l'arbre se range par le nom (complément du 2026-11-05). Le poste ne revalide rien : un refus du serveur (code déjà pris, couleur mal écrite) s'écrit **tel qu'il l'écrit** dans la fenêtre, qui reste ouverte. Créée, la catégorie se relit partout (arbre, bande AJOUTS, « Déplacer vers… ») et devient le nœud courant, vide, prête à recevoir des fichiers.
- **Supprimer** : `DELETE S/categories/{id}` (contrat 1.25), seulement une catégorie **vide et inutilisée**. Le serveur dit pour chaque catégorie ce qui l'empêche de partir (`CategoryDto.DeleteBlockers`, mêmes phrases que l'administration web : éléments rangés dedans, fichiers manquants et fiches hors diffusion compris, sous-catégories, créneau d'horloge ou de séquence, catégorie par défaut d'une racine de scan). « Supprimer la catégorie « X »… » (clic droit sur l'arbre, « Plus d'actions ») est **grisé tant que la liste n'est pas vide**, et la raison est écrite dessous dans le menu, en plus de l'infobulle : un élément grisé se survole rarement. La règle reste au serveur, seul à voir les horloges et les racines ; le poste n'ajoute qu'un garde-fou : si l'arbre, relu après un geste de ce poste, montre des éléments ou des sous-catégories que la liste ne disait pas encore, le geste se grise avec la même phrase.
- **Confirmation en rouge** (« Supprimer la catégorie » / « Garder la catégorie », focus sur le second), comme toute suppression définitive : les réglages de rotation propres à la catégorie partent avec elle. Le serveur revérifie au moment du geste : un **409** arrivé entre-temps (autre poste, administration) s'affiche avec son `detail` mot pour mot, dans un message qui répond à la confirmation et dans la barre d'état, et la liste relue grise le geste.
- **Serveur de moins de 1.25** (`DeleteBlockers` absent) : le geste reste visible, grisé, avec « Ce serveur est trop ancien pour supprimer une catégorie (contrat 1.25 requis) : mettez-le à jour. » ; le poste n'appelle jamais la route (un 404 sans corps ne dirait pas pourquoi). La création reste offerte (contrat 1.14).
- **Droit** `mediatheque.classer` sur la station, comme ranger : sans lui, ni « Nouvelle catégorie… » ni « Supprimer la catégorie… » ne se montrent (menus, palette).
- **Rafraîchir** : après chaque geste, le poste relit catégories, arbre et résultats sans perdre ce qui était choisi (`ReloadSilentlyAsync`, qui rend maintenant la relecture en cours au lieu de rendre la main aussitôt : le geste voit son propre résultat). La synchronisation par versions (contrat 1.14) prévient les autres postes et les autres écrans. Après un déplacement ou un envoi de ce poste, la liste des catégories se relit avec l'arbre : une catégorie vidée redevient supprimable sans attendre.
- **Démonstration** : `DemoMediaStore` crée et supprime comme un serveur 1.25 (mêmes règles, mêmes phrases), sans horloges, séquences ni racines de scan à lui ; les tests y ajoutent des refus et y jouent un serveur ancien.

**Au passage.** La liste disait « La médiathèque ne répond pas » (avec « Réessayer ») après **n'importe quel** refus d'un geste (suppression, déplacement, insertion…), faute de distinguer une panne de lecture d'un refus. Elle ne le dit plus qu'après une lecture échouée (`LoadFailed`) ; un refus s'écrit dans la barre d'état (entier en infobulle). Les éditeurs de programmation relisent les catégories sans `DeleteBlockers` : une même catégorie relue reste égale à elle-même, le choix d'une liste déroulante tient.

**Écarté.**
- Proposer la suppression partout et laisser le serveur refuser : on apprendrait après coup ce qu'on peut savoir avant.
- Recalculer les raisons sur le poste : il ne voit ni les horloges, ni les séquences, ni les racines de scan.
- Déplacer d'office les éléments, ou supprimer en cascade les sous-catégories : vider une catégorie est un geste de rangement à part, qui se voit et s'annule (« Déplacer vers… », Ctrl+Z).
- Créer une sous-catégorie : pas de parent dans le contrat ; à prévoir avec le renommage et le déplacement d'une catégorie.

**Conséquences.** Contrat 1.25 côté serveur et côté poste. Poste : `LibraryCategoryTests` (headless : création, refus écrits tels quels, catégorie choisie partout, geste grisé avec la raison écrite, confirmation en rouge, geste qui suit un déplacement et son annulation, 409 arrivé entre-temps, serveur 1.24, compte sans le droit ; magasin de l'API devant un faux serveur : 409 avec son `detail`, 200 avec la catégorie, serveur 1.24 jamais appelé, création postée et refus, serveur 1.13), `MediaBrowserTests` (panne de lecture et refus distingués). Captures `nouvelle-categorie-1600x900`, `categorie-creee-1600x900`, `supprimer-categorie-1600x900`, `supprimer-categorie-refus-*-1280x720` (dossier `RADIO_SHOTS_DIR_CATEGORIES`).

## Complément du 2026-11-17 — un titre dans plusieurs catégories, côté poste (contrat 1.33)

**Demande.** Un titre qui doit tourner dans deux couleurs obligeait à dupliquer le fichier. Le serveur garde désormais une **catégorie principale**
et des **catégories secondaires** (modèle, générateur, compatibilité : complément du même jour de l'ADR-0006).

**Décision, au poste.**
- **Liste** : une page de catégorie demande aussi les titres qui y sont en secondaire (`MediaQueryDto.IncludeSecondary`, seulement face à un
  serveur 1.33). La colonne Catégorie écrit toujours la catégorie principale ; une ligne présente par une catégorie secondaire porte la marque
  **AUSSI ICI** (pastille libellée, jamais une couleur seule), ailleurs « +1 » suit le nom, l'infobulle liste les autres catégories. L'arbre écrit
  « 15 + 1 » (rangés + aussi là).
- **Gestes** : clic droit « **Ajouter aussi à…** » (la fenêtre de « Déplacer vers… », catégories seulement, catégorie déjà tenue montrée sans
  dépôt possible) ; glisser sur une catégorie **avec Ctrl** (Option sur Mac) : même geste, la phrase du glisser le dit ; clic droit
  « **Retirer de « … »** » dans une catégorie, actif sur les lignes AUSSI ICI seulement (une ligne rangée ici se déplace, elle ne se retire pas ; le
  compte rendu le dit) ; **Ctrl+Z** défait le dernier ajout ou retrait comme un déplacement (un seul geste à défaire : le dernier).
- **Fiche** : « Aussi dans : … » sous la catégorie, et l'en-tête « Gold (+ Nouveautés) ». L'enregistrement de la fiche n'envoie pas de catégorie
  secondaire : le serveur ne les touche pas (`PUT S/media/{id}`), quel que soit le poste.
- **Serveur plus ancien** (`MediaCategoryRules.FirstContractMinor`) : aucun des gestes n'est montré, la liste ne demande pas les secondaires, et un
  glisser avec Ctrl **ne déplace pas à la place** : il est refusé avec la raison écrite. `ApiMediaStore` n'appelle jamais la route face à lui.
- **Démonstration** : `DemoMediaStore` joue un serveur 1.33 (mêmes règles et phrases : `MediaCategoryRules`, `CategoryRules.HasSecondaryItems`), ou
  un serveur plus ancien (`KnowsSecondaryCategories = false`, tests).

**Écarté.** Éditer les catégories secondaires dans la fiche (cases à cocher) : le geste de rangement se fait là où l'on voit les catégories
(liste et arbre), et une fiche enregistrée par un poste plus ancien n'aurait pas pu les perdre de toute façon. Un sous-menu « Ajouter aussi à » de
cent lignes : illisible, la fenêtre filtrable existe déjà.

**Conséquences.** Contrat 1.33 (partagé). Tests headless `LibrarySecondaryCategoryTests` (ajout par la fenêtre et par Ctrl-glisser,
marque, retrait, annulation, fiche, serveur ancien, URL et corps envoyés par `ApiMediaStore`).

**Relecture (2026-11-17).** Un déplacement qui change la nature dit combien de catégories secondaires sont parties (`SecondaryRemoved`) ; la fiche
dit « Plus dans : … » quand l'enregistrement en retire. Ctrl+Z d'un ajout ne retire que les éléments que le serveur dit avoir ajoutés
(`ChangedIds`), pas ceux qu'un autre poste avait déjà mis là. GitBook : plafond par heure (celui de la catégorie principale), perte d'une
catégorie secondaire quand un poste plus ancien annule un déplacement.

## Complément du 2026-11-18 — les catégories secondaires en étiquettes dans la fiche — côté poste

**Constat.** « Aussi dans : … » en texte ne se lisait pas d'un coup d'œil, et rien ne se retirait depuis la fiche : il fallait revenir à la
liste, ouvrir la bonne catégorie et passer par le clic droit.

**Décision.** La fiche montre, sous la **catégorie principale** (libellé « Catégorie principale », toujours à part : elle se change en déplaçant
le titre), une **étiquette** par catégorie secondaire, avec son **✕** pour l'en retirer, puis un champ **« + Ajouter une catégorie »** :

- les propositions s'ouvrent au focus et se filtrent à la frappe (mots dans le chemin, sans casse ni accents ; les noms qui commencent par la
  frappe d'abord) ; chacune écrit son nom et le chemin de son parent (« Club · dans Gold ») pour distinguer deux homonymes ;
- ne sont proposées ni la catégorie principale, ni les étiquettes déjà posées, ni les catégories que la nature **enregistrée** du titre
  n'admet pas (`MediaCategoryRules.CanAlsoBelong`, la règle du serveur) ;
- Entrée ajoute la proposition choisie (la première dès qu'on tape ; ↑ ↓ en changent), un clic aussi ; Échap efface la frappe, puis ferme la
  fiche ;
- chaque geste est **un appel** à `POST S/media/categories` (`MediaCategoryMembershipRequest`), tout de suite, sans Enregistrer ; la barre
  d'état de la fiche dit le résultat (`MediaCategoryRules.Summary`, refus du serveur compris), puis la liste et l'arbre sont relus (marque
  AUSSI ICI, « +1 », compteurs) en gardant la ligne choisie ;
- sans réponse (délai, coupure, mandataire), la fiche relit le titre et dit « peut-être » ou ce que la relecture montre, jamais « impossible » ;
- **lecture seule, avec la raison écrite** : serveur de moins de 1.33, compte sans le droit de classer, fiche hors diffusion, titre sans
  catégorie principale, nature qui n'entre dans aucune autre catégorie.

La sélection multiple garde « **Ajouter aussi à…** » et « **Retirer de « … »** » dans la liste : la fiche ne s'ouvre que sur un titre, et
l'écran n'a pas de fiche de sélection. Ctrl+Z ne défait pas un geste fait dans la fiche (l'étiquette se remet ou se retire d'un geste).

Ceci remplace l'alternative écartée plus haut (« éditer les catégories secondaires dans la fiche ») : ce sont des étiquettes à geste immédiat,
pas des cases enregistrées avec la fiche, et l'enregistrement de la fiche n'envoie toujours aucune catégorie secondaire. Aucun changement du
contrat ni du serveur. Tests headless `SheetSecondaryTagsTests`.

## Complément du 2026-12-01 — créer un sous-dossier dans le dossier sélectionné — côté poste

- **Constat** : le serveur accepte un parent depuis le contrat 1.19 (`VirtualFolderCreateRequest.ParentId`, nom unique par chemin), mais le
  poste créait toujours à la racine des dossiers.
- **Décision** : « Nouveau dossier… » crée dans le **dossier sélectionné de l'arbre au moment où la fenêtre s'ouvre** (`MediaLibraryScreenViewModel.FolderParent`),
  à la racine si le nœud choisi n'est pas un dossier (catégorie, type, état). Le titre de la fenêtre le dit (« Nouveau dossier dans « X » ») ;
  changer de sélection pendant la saisie ne déplace pas la création. Même règle depuis la fenêtre « Déplacer vers… ».
- `IMediaStore.CreateFolderAsync(name, parentId)` ; `ApiMediaStore` envoie `parentId` (`null` à la racine). Pas de nouvelle garde de version :
  le parent fait partie du contrat 1.19, comme la route ; un serveur plus ancien répond 404 sans corps et le poste écrit qu'il est trop ancien.
- **Démonstration** (`DemoMediaStore`) alignée sur le serveur : parent connu, chemin matérialisé, nom unique dans son parent, nœud `fol:<parent>`
  dans l'arbre, refus de supprimer un dossier qui a des sous-dossiers.
- Tests : `SubfolderTests` (Radio.Client.Desktop.Tests).
- **Sans réponse** (relecture indépendante) : un délai ou une coupure pendant la création n'est plus annoncé « Dossier non créé ». Le poste relit
  l'arbre et dit ce qui s'est passé : créé (le dossier est dans l'arbre relu, il devient la cible), « n'apparaît pas encore » (absent de
  l'arbre relu : la demande peut encore attendre au serveur et aboutir après la relecture, le poste n'affirme donc pas un échec), ou
  peut-être créé (arbre impossible à relire). `RefreshTreeAsync` rend désormais vrai ou faux selon que l'arbre a été relu.
- Déplier le parent n'est pas nécessaire : les dossiers virtuels ne se replient pas, un sous-dossier se voit toujours sous son parent.

## Complément du 2026-12-01 — déplacer un dossier virtuel depuis le poste (contrat 1.36)

- **Serveur**  : `POST S/media/folders/{id}/move` (`VirtualFolderMoveRequest`), le dossier emporte ses sous-dossiers
  et ses éléments, chemins du sous-arbre réécrits ; refus : dans lui-même ou un sous-dossier (409), nom pris dans le dossier d'arrivée (409),
  parent inconnu (400), dossier inconnu (404 écrit). Contrat recopié tel quel (`Media.cs`).
- **Poste** : glisser un dossier de l'arbre (`MediaLibraryScreenView.FolderFormat`) sur un autre dossier, ou sur le groupe « Dossiers » pour la
  racine ; ou clic droit « Déplacer le dossier vers… », la fenêtre de « Déplacer vers… » en mode dossier (`MoveTargetPickerViewModel.Folder`) :
  racine et dossiers, sauf lui-même et ses sous-dossiers, son dossier actuel marqué ICI. Les refus du serveur sont dits avant le geste
  (`MediaBrowserViewModel.FolderMoveRefusal`, règle partagée `VirtualFolderMoveRules.IsInsideItself`) ; un refus du serveur est écrit tel quel ;
  sans réponse (délai, coupure), le poste écrit que le dossier est **peut-être** déplacé et relit l'arbre.
- **Compatibilité** : `IMediaStore.CanMoveFolders` = droit de classer **et** `ServerContractMinor >= VirtualFolderMoveRules.FirstContractMinor`
  (36). Face à un serveur plus ancien, le menu reste visible mais grisé, la raison écrite dessous ; rien n'est envoyé. Un 404 sans corps (route
  absente malgré la version annoncée) devient le même message.
- **Arbre** : `RefreshTreeAsync` rebâtissait l'arbre seulement si des nœuds apparaissaient ou disparaissaient ; un nœud qui change de parent ou de
  nom le rebâtit désormais aussi (sinon le dossier déplacé restait affiché à son ancienne place).
- **Démonstration** : `DemoMediaStore.MoveFolderAsync`, mêmes règles et phrases que le serveur ; `KnowsFolderMove = false` joue un serveur ancien.
- Tests : `FolderMoveTests` (Radio.Client.Desktop.Tests).
- **Relecture indépendante (poste)** : le serveur pose une question quand le déplacement change ce que tire une horloge ou une séquence d'un
  dossier ancêtre (`VirtualFolderMoveResultDto.Applied` faux) : le poste la pose (« Déplacer le dossier » / « Annuler ») et renvoie la demande
  confirmée seulement sur oui ; sur non, « laissé à sa place », sans erreur. Sans réponse, le poste relit l'arbre et dit « déplacé » ou
  « n'apparaît pas encore » (la demande peut attendre au serveur et aboutir après la relecture : pas d'échec affirmé) d'après lui (« peut-être » seulement si l'arbre ne se relit pas), jamais en erreur. La démonstration suit le sous-arbre par
  `ParentId` et répond à un dossier inconnu comme le 404 écrit du serveur ; elle n'a pas d'horloge qui tire dans un dossier, donc jamais de question.

## Complément du 2026-12-01 — un choix de catégorie n'est plus annulé en silence (« des fois, il annule la modification ») — côté poste

Deux fenêtres laissaient la fiche se croire enregistrée alors que le serveur n'avait pas le choix de l'opérateur ; la relecture suivante
(écho de synchronisation, souvent celui de notre propre enregistrement) remettait alors la catégorie du serveur, sans bandeau :

- **relecture silencieuse** : la fiche écrivait ses champs, puis attendait l'historique avant d'enregistrer sa signature. Une catégorie
  choisie pendant cette attente entrait dans la signature « enregistrée » ;
- **enregistrement** : la signature était prise *après* la réponse du serveur. Un champ changé pendant l'enregistrement passait pour
  enregistré.

Désormais `MediaDetailViewModel.LoadAsync` lit tout d'abord (fiche, catégories, historique), puis écrit les champs et la signature d'un seul
tenant, sans attente entre les deux. Une relecture silencieuse (`OnExternalChangeAsync`) qui trouve la fiche modifiée pendant sa lecture
n'écrase rien et montre le bandeau « Modifié ailleurs · Recharger ». L'enregistrement retient la signature de **ce qui est parti** au
serveur : un champ changé pendant l'envoi reste à enregistrer. « Recharger », demandé par l'opérateur, remplace toujours les champs. Aucun
changement du contrat ni du serveur. Tests `SheetCategoryRevertTests`.

## Complément du 2026-12-01 — les catégories à cocher dans la fiche (« catégoriser un fichier directement dans sa fiche, avec des cases à cocher comme dans mAirList, plus lisibles ») — côté poste

**Décision.** Sous les étiquettes, la fiche montre un **arbre de catégories à cocher** (`SecondaryCategoryCheck`, construit avec
`CategoryTreePickerViewModel` : ordre, parents et chemins de la médiathèque) :

- n'y figurent que les catégories que la nature **enregistrée** du titre admet (`MediaCategoryRules.CanAlsoBelong`), celles où il est déjà
  en secondaire (pour pouvoir l'en retirer), la catégorie principale, et les parents de tout cela en contexte (texte grisé, sans case) ;
- la **catégorie principale** reste désignée à part : marquée PRINCIPALE, **sans case**, elle se change toujours dans la liste
  « Catégorie principale » ;
- **chaque case est un geste immédiat**, exactement celui des étiquettes (`ChangeSecondaryAsync`) : un appel `POST S/media/categories`,
  sans Enregistrer, même compte rendu, même refus écrit (la case revient à l'état du serveur), même « peut-être » quand la réponse se
  perd (la case montre ce que la relecture a trouvé), même garde contre une relecture concurrente (`_secondaryVersion`).
  La case est liée dans les deux sens ; la fiche la remet ensuite à l'état qu'elle connaît. La commande ne se désactive jamais (une case
  désactivée perdrait le focus clavier) ;
- **lecture seule** (serveur de moins de 1.33, sans le droit de classer, fiche hors diffusion, sans catégorie principale, nature sans autre
  catégorie) : l'arbre ne se montre pas, la raison est écrite comme pour les étiquettes ;
- **les étiquettes restent** au-dessus des cases, avec le champ « + Ajouter une catégorie ». Les étiquettes sont le résumé lisible d'un
  coup d'œil (l'arbre peut défiler, une case cochée peut être hors de vue), la seule vue en lecture seule, et le ✕ retire sans chercher la
  case ; le champ reste le chemin le plus court au clavier quand on connaît le nom. Les trois agissent sur le même état et le montrent
  aussitôt : cocher fait apparaître l'étiquette, ✕ décoche la case.

Ceci ne revient pas sur l'alternative écartée le 2026-11-17 (« cases enregistrées avec la fiche ») : ce ne sont pas des champs de la fiche,
l'enregistrement n'envoie toujours aucune catégorie secondaire (`IsDirty` n'en dépend pas). Aucun changement du contrat ni du serveur.

**Écarté.** Remplacer les étiquettes par les cases (perte du résumé et de la lecture seule lisible) ; montrer toutes les catégories avec des
cases désactivées pour les natures exclues (bruit, et contraste des cases désactivées) ; désigner la catégorie principale dans l'arbre (la
demande la garde à part ; voir la question ouverte ci-dessous).

**Question ouverte.** Dans mAirList, les catégories d'un élément sont toutes équivalentes. Si « comme dans mAirList » voulait aussi dire
« choisir la catégorie principale dans le même arbre », c'est une décision produit (le changement de principale passe aujourd'hui par la
liste, avec ses règles de nature) : non tranchée ici.

**Conséquences.** Tests headless `SheetCategoryChecksTests` (cocher et décocher au clic et à l'Espace, focus gardé, principale sans case,
nature, refus, réponse perdue, lecture seule, serveur ancien, enregistrement sans catégorie secondaire) et deux cas de plus dans
`SheetCategoryRevertTests` (case cochée pendant une relecture silencieuse, deuxième case pendant un geste en cours). Capture
`fiche-cases-1600x900`. Pas de repli ni de recherche dans l'arbre : il défile au-delà de 220 px (à revoir si une station a des centaines de
catégories admises).

**Relecture (2026-12-01).**
- **Case cochée pendant une relecture, un enregistrement ou un autre geste** : elle n'est plus remise en silence. L'état voulu est noté par
  catégorie, la case le montre, la barre d'état le dit (« « Club » cochée : l'ajout part dès que la fiche a fini de se relire ou de
  s'enregistrer ») et le geste part dès que la fiche est libre, un appel à la fois. C'est fréquent : chaque geste réussi provoque un écho de
  synchronisation qui relit la fiche. Le dernier clic l'emporte : un double clic sur la même case pendant l'ajout finit décochée (l'ajout
  fait, le retrait suit). Si la fiche ne permet plus le geste entre-temps (droit, hors diffusion, principale ou nature en attente), rien ne
  part et c'est écrit. La garde `_secondaryVersion` protège le résultat comme pour un geste direct.
- **Principale ou nature choisies sans être enregistrées** : l'arbre suit l'état enregistré, donc il se cache et la fiche écrit « Enregistrez
  d'abord la nouvelle catégorie principale : les cases suivent la catégorie enregistrée. » (ou « … la nouvelle nature … »). Sans cela,
  cocher la future principale l'aurait envoyée en secondaire. Le champ « + Ajouter une catégorie » garde son comportement antérieur.
- **Focus clavier** : les cases se mettent à jour sur place tant que l'arbre garde sa forme ; quand il se reconstruit (catégorie créée ou
  renommée ailleurs, catégorie gardée seulement parce qu'elle était secondaire et qu'on vient de décocher), la vue remet le focus sur la
  case de la même catégorie, sinon sur la case la plus proche de l'ancienne place.
- **Réponse perdue et relecture impossible** : la case reprend l'état d'avant le geste, que la fiche connaît encore, et la barre d'état dit
  « peut-être … rechargez-la avant de recommencer ». Pas de case à trois états : l'état inconnu est écrit, et « Recharger » le lève.
- Parents de contexte en `Brush.Text.Secondary` (le gris des légendes restait trop pâle pour un nom de catégorie) ; une seule infobulle par
  ligne.

**Seconde relecture (2026-12-01).**
- **Compte rendu cumulé** : quand la file part en plusieurs gestes, la barre d'état les écrit tous, refus et « peut-être » d'abord (« … n'est
  pas de la même nature que cette catégorie. « Titre » ajouté aussi à « C ». … ») ; un succès n'efface plus un refus ni un doute écrit juste
  avant, et la phrase reste en erreur. Un seul vidage à la fois, même quand la fin d'un geste relance la file pendant qu'il tourne.
- **Ordre des clics** : la file est une liste ; un nouveau clic sur une case déjà notée la remet en fin de file avec son dernier état.
- **Fermer la fiche avec des cases en attente** : la fermeture le demande (« Des cases attendent encore d'être envoyées (« Club ») : elles
  ne le seront pas. » · Fermer sans les envoyer / Continuer l'édition). Confirmée, la file est vidée : rien ne part après la fermeture, où
  un refus ne serait vu par personne. Les cases en attente ne rendent pas la fiche « modifiée » : ce ne sont pas des champs.
- **« Recharger » demandé par l'opérateur** (pied de la fiche ou bandeau « Modifié ailleurs ») : la file est vidée avant la relecture, et la
  fiche écrit « Fiche rechargée. Cases non envoyées : … ». Recharger veut dire « montrez-moi le serveur » : un geste qui partirait juste
  après contredirait ce que l'opérateur vient de demander à voir. Les relectures silencieuses (échos de synchronisation) gardent la file.

Tests de plus : `SheetCategoryRevertTests` (case cochée pendant une relecture, décochée pendant un enregistrement, deuxième case pendant un
geste, double clic sur la même case, deux cases en attente dont une refusée), `SheetCategoryChecksTests` (principale ou nature en attente, focus rendu après reconstruction).
