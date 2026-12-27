# ADR-0025 — Séquences musicales séparées des horloges

[English](0025-sequences-musicales.md) · **Français**

**Date** : 2026-09-22 · **Statut** : accepté · **Origine** : analyse d'une base mAirList de production

## Contexte
Chez mAirList, une heure est le produit de deux objets : le **modèle d'heure** (`templates`) donne la structure — top horaire, blocs
musicaux avec durée, écrans pub, remplissage — et le **modèle musical** (`musictemplates`) donne la couleur — pour chaque bloc, la suite
ordonnée des dossiers à tirer en boucle. La grille jour × heure affecte les deux indépendamment : 4 structures suffisent pour toute la
semaine de la station pilote, et 19 couleurs (journée, nuit, électro du week-end…) changent la musique sans toucher à la structure.
Chez nous, jusqu'ici, l'horloge portait les deux (créneaux `Pick` avec source, créneaux `Template` référençant une séquence propre) :
changer la couleur d'une tranche obligeait à dupliquer l'horloge.

## Décision
- **Le bloc est le lien entre l'horloge et la séquence.** Un créneau d'horloge `Template` ou `Fill` porte un numéro de **bloc**
  (`ClockSlot.Block`, 1 par défaut) ; un créneau de séquence porte le sien (`MusicTemplateSlot.Block`). À la génération, un créneau
  `Template` sans séquence propre — et tout créneau `Fill` sans source — boucle sur **les créneaux de ce bloc dans la séquence affectée
  à l'heure**. Si la séquence n'a pas ce bloc, tous ses créneaux servent (repli explicite, pas d'heure vide). Sans séquence du tout, la
  génération écrit un conflit « Aucune séquence musicale » et laisse le créneau vide : aucune source implicite.
- **La grille affecte les deux** : `GridAssignment.MusicTemplateId` et `GridException.MusicTemplateId` (nullable), résolus par
  `GridResolver.ResolveBoth` avec **la même précédence** que l'horloge (exception d'heure > exception de journée > rotation la plus
  spécifique > défaut). Une exception sans séquence signifie « aucune » : on ne mélange pas l'exception et la case de grille qu'elle
  remplace. L'heure générée mémorise la séquence utilisée (`LogHour.MusicTemplateId`), visible dans l'aperçu de GÉNÉRER et le log.
- **Une séquence propre au créneau l'emporte** sur celle de la grille (`Template` avec `MusicTemplateId`) : les horloges spéciales
  (émission thématique) restent possibles sans passer par la grille.
- **Éditeur dans Programmation** (onglet SÉQUENCES) : liste des séquences, blocs numérotés, suite de catégories par bloc (ajout,
  ordre, retrait), création, duplication, enregistrement ; l'onglet GRILLE affecte horloge + séquence (AFFECTER) ou la séquence seule,
  et l'écrit dans la case (code de la séquence à droite du nom de l'horloge). Sans interface dans les ViewModels : tout est testé.
- **Import mAirList** : `program sequence import <station> <fichier.csv>` (lignes `CODE;Nom;bloc;CAT1,CAT2,…`), après conversion des
  dossiers en catégories ; les modèles de la station pilote passent par ce fichier au jalon 13 (le générateur du fichier depuis `musictemplates`
  vit avec l'outil de migration, pas dans le serveur).

## Écarté
- **Fusionner séquence et horloge** (état antérieur) : chaque variante de couleur dupliquait la structure ; 4 × 19 horloges dans la base de la station pilote.
- **Une séquence par horloge** (référence unique) : ne couvre pas « même structure, couleur différente selon l'heure », qui est
  exactement le cas d'usage.
- **Un bloc implicite par position** (1er créneau musical = bloc 1…) : fragile dès qu'on insère un jingle ; le numéro explicite
  se lit dans l'éditeur et dans le CLI.
- **Suppression de séquence depuis le client** : pas de route tant que la grille peut la référencer ; on renomme ou on remplace.
  À ajouter avec une vérification de références quand le besoin apparaîtra.

## Conséquences
- Migration EF `MusicSequences` (colonnes `Block`, `MusicTemplateId` sur grille, exceptions, heures de log) ; contrat 1.x compatible
  (champs optionnels avec valeur par défaut).
- `LogGenerator.GenerateHour(hour, clock, gridTemplate)` ; `HourPlan.MusicTemplate` ; `SchedulingService` valide l'existence de la
  séquence à l'écriture de la grille.
- CLI : `program sequences`, `program sequence set <station> <code> --b1 … --b2 …`, `program grid … --sequence CODE|none`,
  `program exception … --sequence CODE`, `program sequence import`.
- Client : `ILogStore.GetTemplatesAsync / SaveTemplateAsync / GetCategoriesAsync`, `GridEditorViewModel` (valeur de case = horloge +
  séquence), `SequenceEditorViewModel`, `SequenceEditorPanel`, lancement `--sequences`.

## Complément du 2026-11-11 — supprimer une séquence depuis le poste (« Ajouter la possibilité de supprimer une séquence si elle n'est utilisée par aucun bloc »)

La décision d'origine écartait la suppression depuis le client « tant que la grille peut la référencer », à ajouter « avec une vérification de
références quand le besoin apparaîtra ». Cette vérification existe depuis le complément ADR-0047 du 2026-11-01
 (`SchedulingService.DeleteTemplateAsync`). Le besoin est là : le poste n'avait aucun moyen de retirer une
séquence créée par erreur ou devenue inutile.

- **Route** : `DELETE S/templates/{id}` (contrat 1.28), droit `programmation.horloges`, celui de `PUT S/templates` : qui écrit une séquence
  peut la supprimer. 200 avec la séquence supprimée, 409 avec la raison, 404 « séquence inconnue », audit `sequence.delete` (refus compris).
- **Règle inchangée, en un seul endroit.** Une séquence part seulement quand plus rien ne la cite : ni créneau d'horloge (séquence propre au
  créneau), ni case de grille, ni exception de date, toutes listes et toutes rotations confondues, dates passées comprises. Aucune base
  n'impose cette règle (pas de clé étrangère) : elle tient dans `SchedulingService.TemplateDeleteBlockersAsync`, que la suppression appelle
  avant d'écrire. Le refus est la première raison de cette liste : la suppression et les raisons affichées ne peuvent pas diverger. Les
  phrases elles-mêmes sont dans le contrat (`SequenceDeletion.Blockers`) : la démonstration du poste répond avec les mêmes mots.
- **Le poste sait avant de demander.** `MusicTemplateDto.DeleteBlockers`, rempli par `GET S/templates` et par la réponse de
  `PUT S/templates` : les raisons en mots d'opérateur (codes des horloges, nombre de cases, nombre d'exceptions) ; vide : elle peut partir ;
  null : serveur plus ancien. Elles sont calculées pour toutes les séquences de la station en trois requêtes groupées, pas une par séquence.
  Le poste grise son bouton avec ces phrases ; le serveur revérifie toujours (un autre poste a pu poser la séquence entre-temps).
- **Les heures déjà générées ne changent pas.** Une heure de log est une copie figée : ses lignes restent, `LogHour.MusicTemplateName` garde
  le nom de la séquence, `LogHour.MusicTemplateId` garde son ancien identifiant (simple trace, jamais relue pour tirer). Régénérer une heure
  suit la grille du moment.

### Écarté
- **Détacher d'office** (vider les cases et les créneaux qui citent la séquence) : une suppression qui réécrit la grille en silence laisse
  des heures sans couleur à la génération suivante (« Aucune séquence musicale »). L'opérateur réaffecte d'abord, en voyant ce qu'il change.
- **Ignorer les exceptions passées** : une exception de date passée ne sert plus à la génération, mais la règle reste la même partout,
  l'API et le poste ; l'opérateur la supprime dans l'onglet GRILLE. À revoir si le cas gêne en exploitation.
- **Un second chemin de calcul pour l'affichage** (compter côté poste d'après la grille qu'il a lue) : le poste ne lit que la grille de la
  liste affichée ; ses comptes divergeraient de la règle du serveur.

### Conséquences
- Contrat 1.28, ajouts compatibles : un poste 1.27 ignore `deleteBlockers` et n'appelle pas la route ; un poste 1.28 face à un serveur plus
  ancien (`deleteBlockers` absent) n'offre pas la suppression. Pas de migration de base.
- Tests : `SequenceDeletionTests` (raisons, requêtes groupées, heures générées intactes), `SequenceDeleteApiTests` (200, 409 par nature
  d'usage, 404, droits, poste 1.27).

### Relecture du 2026-11-11 — références pendantes et demandes simultanées
La première version laissait trois chemins vers une séquence supprimée encore citée, ou vers une erreur interne :
- **Horloge enregistrée après la suppression** (un poste qui gardait l'horloge modifiée à l'écran) : `SaveClockAsync` ne vérifiait pas que la
  séquence d'un créneau existe, et l'heure générée sortait vide. Un créneau qui cite une séquence inconnue de la station est maintenant
  refusé (400, `SchedulingService.UnknownSequenceInSlot` : « Créneau n : la séquence musicale n° x n'existe pas (ou plus)… »).
- **Vérification puis suppression sans verrou** : une case de grille, une exception ou une horloge écrite entre les deux citait une séquence
  disparue. La suppression et toute écriture qui cite une séquence (grille, exception, horloge) passent par un **verrou sur la ligne de la
  séquence**, pris en premier dans une transaction (`LockTemplatesAsync` : sur MariaDB `SELECT … FOR UPDATE`, verrou exclusif de la
  ligne ; sur SQLite une écriture sur la ligne, qui prend le verrou d'écriture de la base) : l'une attend l'autre, et la seconde voit ce que la première a écrit (refus de
  la suppression, ou refus de l'écriture). Dans la transaction de l'appelant quand il en a une.
  **Pas de clé étrangère** : une base qui contiendrait déjà une référence pendante ferait échouer la migration.
- **Deux suppressions simultanées** : la seconde recevait 500 (`DbUpdateConcurrencyException`). Elle attend la première et rend 404
  « La séquence X a déjà été supprimée. ».
- Au passage, `PUT S/templates` avec le numéro d'une séquence supprimée la recréait sous un autre numéro : refusé (409, « … n'existe plus
  dans cette station : elle a été supprimée. Pour la garder, enregistrez-la comme une nouvelle séquence (Dupliquer). »).

Tests : `SequenceDeletionTests` (créneau qui cite une séquence supprimée ou d'une autre station ; entrelacement forcé dans les deux sens pour
la grille, les exceptions et les horloges ; écritures et suppressions en concurrence libre sans référence pendante ; deux suppressions
simultanées ; enregistrement d'une séquence supprimée), `SequenceDeleteApiTests` (400, 409, 200 + 404). Tests MariaDB : voir la deuxième relecture.

### Deuxième relecture du 2026-11-11 — MariaDB, transaction partagée
Sur MariaDB (REPEATABLE READ), une **transaction partagée** par plusieurs écritures lit souvent avant d'appeler le service :
son instantané est alors pris **avant** le verrou, et une vérification par lecture ordinaire ne voyait pas ce qu'un poste avait validé
entre-temps (la suppression pouvait manquer une case posée, une case pouvait citer une séquence supprimée). Les lectures qui décident se font
maintenant dans l'état valide le plus récent : l'existence des séquences par la lecture verrouillante qui prend le verrou
(`SELECT … FOR UPDATE`), ce qui cite la séquence à supprimer par des lectures verrouillantes (`LOCK IN SHARE MODE`, `CurrentUsesAsync`).
SQLite n'est pas concerné (la transaction tient le verrou d'écriture, ses lectures sont à jour). Les phrases restent celles de
`SequenceDeletion.Blockers`, pour la liste comme pour le refus.

L'audit du perdant d'un double clic n'est plus un échec : « … par l'API : déjà supprimée par une autre demande ».

Tests sur MariaDB 10.11 (`SequenceDeletionMariaDbTests`, 14, instance portable éphémère démarrée par `MariaDbFixture` : variable
`RADIO_MARIADB_PORTABLE` quand elle n'est pas dans un dossier parent des tests ; ignorés sans MariaDB) : écriture pendant la suppression et
suppression pendant l'écriture qui attendent réellement le verrou de ligne (grille, exception, horloge) ; suppression en transaction partagée qui voit
une utilisation validée par un poste après sa première lecture ; écriture qui ne peut pas citer une séquence supprimée entre-temps ; 25 courses libres sans référence pendante ni erreur interne. Ils échouent sans
le verrou (`FOR UPDATE` retiré) et sans les lectures verrouillantes.

## Complément du 2026-11-11 — supprimer une séquence : le poste

La décision d'origine écartait la suppression depuis le client, « à ajouter avec une vérification de références quand le besoin apparaîtra ».
Le serveur porte cette vérification depuis le 2026-11-01 et l'expose depuis le contrat 1.28 : route
`DELETE S/templates/{id}` et `MusicTemplateDto.DeleteBlockers` (la règle, ses phrases et la décision côté serveur sont dans l'ADR-0025, complément du même jour).

- **Un bouton « Supprimer… » dans l'en-tête de SÉQUENCES**, sur la séquence affichée, à côté de Dupliquer. Il est **grisé tant que le
  serveur donne une raison** (`DeleteBlockers` : horloges qui la citent, nombre de cases de grille, nombre d'exceptions de date). La raison
  est en infobulle (règle du design system : désactivé = atténué, raison en infobulle) **et écrite sous le titre** (« Ne peut pas être
  supprimée. … ») : une infobulle sur un bouton grisé se découvre mal. Le poste ne recompte rien lui-même : il ne lit que la grille de la
  liste affichée, ses comptes divergeraient de la règle du serveur.
- **Confirmation destructive** (« Supprimer la séquence X ? », choix sûr « Garder la séquence ») qui dit que **les heures déjà générées ne
  changent pas**. Après la suppression, la liste est relue et la séquence qui prend la place est affichée (la précédente si c'était la
  dernière ; une nouvelle séquence si la liste est vide). La grille et les horloges relisent aussitôt leurs listes de choix.
- **Comme une horloge** pour les cas limites : une séquence jamais enregistrée n'a rien à supprimer (bouton grisé, « Annuler » abandonne la
  saisie) ; une séquence modifiée non enregistrée se supprime, la confirmation dit que ses modifications partent avec elle.
- **Le serveur reste juge.** Un 409 arrivé entre la lecture et le geste s'écrit avec la phrase du serveur (« Séquence X non supprimée : … »,
  barre d'état et message), jamais un « refusé » inventé ; la liste relue grise le bouton avec cette raison, et les modifications en cours
  restent à l'écran. Un 404 écrit par le serveur : elle a déjà été supprimée ailleurs, la liste relue le montre.
- **Pas de réponse n'est pas un refus** (délai, coupure, mandataire, erreur interne après l'écriture) : `SequenceDeleteUnknownException`,
  le poste relit la liste avant de conclure — « supprimée » si elle n'y est plus, « toujours dans la liste relue » sinon, « peut-être
  supprimée » si la liste elle-même ne se relit pas. Il ne redemande jamais la suppression de lui-même.
- **Compatibilité.** Serveur de moins de 1.28 (`ApiLogStore.DeletesTemplates` faux) : bouton grisé, « Ce serveur est trop ancien… », la
  route n'est jamais appelée. Serveur qui annonce 1.28 sans donner les raisons, ou sans la route (la copie du serveur de ce dépôt : 404 du
  routage, sans corps) : grisé, ou « Ce serveur ne sait pas supprimer une séquence », jamais un refus ni une suppression supposée.
- **Le bouton suit ce poste.** Une grille, une exception ou une horloge enregistrée ici fait relire aussitôt ce qui retient chaque séquence
  (`GridEditorViewModel.Written`, `ClockEditorViewModel.Saved` / `Deleted` → `SequenceEditorViewModel.RefreshUsageAsync`), sans toucher à
  l'édition en cours ; ce qui change ailleurs arrive par la synchronisation (ADR-0048).
- **Démonstration** : `DemoLogStore` répond comme un serveur 1.28, avec la règle et les phrases du contrat (`SequenceDeletion.Blockers`).

### Écarté
- **« Supprimer » dans un menu « … »** comme dans HORLOGES : l'onglet n'a pas d'autre action secondaire à y ranger, et la demande est de
  rendre la suppression possible, donc visible.
- **Bouton toujours actif qui explique au clic** : contraire à la règle « désactivé = atténué » et à la suppression d'une catégorie.
- **Retirer d'office la séquence des cases qui la citent** : une suppression qui réécrit la grille laisserait des heures sans couleur.

Tests : `SequenceDeleteTests` (headless : grisé avec la raison, mise en page à 1280 px, suppression confirmée et voisine affichée, jamais
enregistrée / modifiée, refus arrivé entre-temps, grille de ce poste, serveur ancien ; magasin de l'API devant un faux serveur : 200, 409,
404, sans réponse, serveur 1.27, route absente ; démonstration : règle du serveur).

### Relecture du 2026-11-11 — ce que ce poste n'a pas encore enregistré, et la suppression en vol
- **Le travail non enregistré de ce poste compte.** Une horloge modifiée dans HORLOGES ou des cases modifiées dans GRILLE qui citent la
  séquence grisent « Supprimer… » avec leur raison (« L'horloge STD, non enregistrée, la cite : … », « La grille, non enregistrée, la pose
  sur 2 case(s) : … ») ; le serveur ne le sait pas encore, le poste si (`SequenceEditorViewModel.UnsavedUses`, posé par
  `LogEditorViewModel` ; relu quand ces onglets changent d'état et au retour dans SÉQUENCES). La confirmation ne dit plus « plus rien ne
  s'en sert » mais « aucune horloge, case de grille ni exception de date enregistrée ».
- **Après une suppression**, la grille et les horloges relisent leurs listes de choix ; une horloge modifiée garde ses modifications
  (`ClockEditorViewModel.RefreshSequencesAsync`). Une séquence supprimée ailleurs mais encore citée par ce qui est à l'écran se dit
  « séquence supprimée » (créneau, case, exception), jamais « #4 » ; l'enregistrer est refusé par le serveur avec sa phrase.
- **Pendant la suppression**, jusqu'à la réponse (ou son délai), l'onglet reste occupé (compteur : une relecture qui finit ne le libère
  plus) et sa saisie est inactive ; une relecture venue de la synchronisation attend la fin. À la fin, la voisine ne remplace que la séquence
  supprimée : une autre séquence ouverte entre-temps reste, avec ses modifications. Plus généralement, une relecture qui finit après que
  l'opérateur a commencé une modification ne la recharge pas ; de deux relectures simultanées, la plus récente l'emporte (plus de liste
  doublée). « Recharger » du bandeau « modifié ailleurs » abandonne explicitement les modifications avant de relire.
- « INUTILISÉE » ne s'affiche plus quand le serveur dit que la séquence sert ailleurs que dans la grille de la liste principale (écrans).

Tests (`SequenceDeleteTests`, 12 de plus) : horloge et grille non enregistrées, listes de choix relues après suppression (horloge propre et
modifiée), séquence supprimée ailleurs nommée telle, suppression en vol avec relecture de synchronisation (réponse reçue ou perdue), séquence
ouverte et modifiée pendant le vol, relecture lente pendant une saisie, deux relectures simultanées, suppression dont la liste ne se relit
pas. Chacun a été vérifié en remettant le défaut correspondant dans le code (mutations) : il échoue.

### Deuxième relecture du 2026-11-11 — séquence supprimée ailleurs pendant sa modification
Si un autre poste supprime la séquence que ce poste modifie, la liste relue ne la contient plus : le formulaire restait, et « Enregistrer »
envoyait le numéro 0, ce qui la **recréait** sous un nouveau numéro en annonçant « enregistrée ». Le poste garde maintenant le numéro de la
séquence éditée (le serveur répond 409 « n'existe plus… Dupliquer », affiché tel quel) et le dit dès la relecture : « La séquence X vient
d'être supprimée par un autre poste : « Dupliquer » la garde comme nouvelle séquence avec vos modifications, « Annuler » les abandonne. »
« Dupliquer » en fait une nouvelle séquence, code et modifications gardés ; jamais de recréation silencieuse. La démonstration refuse de même
le numéro d'une séquence supprimée. « INUTILISÉE » ne s'affiche plus quand une horloge ou une grille non enregistrée de ce poste la cite.
Tests : `SequenceDeleteTests` (relecture par synchronisation ou par une grille enregistrée ici, Enregistrer refusé puis Dupliquer, Annuler).

## Complément du 2026-11-17 — catégories rangées par dossier dans l'éditeur — côté poste

**Constat** (capture de l'onglet SÉQUENCES) : ajouter une catégorie à un bloc passait par une liste déroulante qui listait toutes les
catégories à plat. Sur une station importée de mAirList (plus de cent catégories, bruitages, jingles, pubs et corbeilles compris), elle
ne se lisait pas. L'éditeur d'horloges avait la même liste pour la source d'un « titre tiré » et pour les cas d'un créneau Condition.

**Décision**, côté poste seulement (le contrat ne change pas : les catégories et leur `ParentId` sont déjà lus par la médiathèque) :

- **Un sélecteur en arbre partagé** (`CategoryTreePickerViewModel`, vue `CategoryTreePicker`) : chaque catégorie sous sa parente, dans
  l'ordre de la médiathèque (`CategoryOrder.PreOrder` : numéros de la station, puis noms, ce qu'un signe met à part en dernier), dossiers
  repliés, pastille de nature (MUS, JIN, PUB… montrée avec « Toutes » ou sur ce qui n'est pas de la musique). **Musique** par défaut,
  **Toutes** sur demande ; une recherche qui ne trouve rien en musique dit combien elle trouve ailleurs. La recherche porte sur le chemin et le
  code, déplie les dossiers qui contiennent un résultat et garde les parents, atténués, pour situer. La ligne active, celle qu'Entrée prend,
  porte un filet de 3 px (comme les résultats de recherche, ≥ 3:1).
- **SÉQUENCES** : un volet **CATÉGORIES** à droite des blocs. On glisse une catégorie dans un bloc : un trait montre le rang exact
  (moitié haute d'une case = avant elle), le bloc visé est souligné ; sur « Ajouter un bloc », un bloc de plus commence par elle. Les cases
  d'un bloc se glissent aussi par leur poignée, dans le bloc ou vers un autre (le geste que le poste Avalonia n'avait pas encore).
  « Ajouter une catégorie… » remplace la liste déroulante du bloc et ouvre la **fenêtre d'ajout** (même arbre, recherche), qui dit où la
  catégorie ira. `SequenceEditorViewModel.InsertCategory`, `AddBlockWith`, `OpenAddAt` ; l'enregistrement ne change pas (positions
  renumérotées bloc par bloc).
- **Clavier complet** : Inser ouvre la fenêtre pour placer la catégorie après celle choisie ; ↓ dans la recherche descend sur le résultat
  actif, ↑ ↓ parcourent, → ← déplient et replient, Entrée ou double-clic prend, Échap efface la recherche puis ferme ; la catégorie ajoutée
  reçoit le clavier (Ctrl+↑/↓, Suppr). Leçons de les commandes des lignes se lisent sur le contexte du sélecteur
  (`$parent[CategoryTreePicker]`), pas sur celui d'une liste ; ↓ puis Entrée prend la ligne active. Un conteneur de classe `keepskeys`
  garde ses touches de navigation sans modificateur (`KeyRouter`) : Suppr ou Entrée dans l'arbre ne visent pas la liste de l'écran derrière ;
  les touches de fonction (FADE, STOP) passent toujours. Dans SÉQUENCES, `ProgrammingScreenViewModel.SequencePickerHasFocus` tient aussi
  Ctrl+↑/↓ à l'écart tant que le clavier est dans le volet.
- **HORLOGES** : le même sélecteur choisit la catégorie d'un titre tiré, d'un remplissage et d'un cas « Titre tiré » (bouton « CODE · chemin »,
  arbre déplié dessous, catégorie actuelle marquée ACTUELLE). Il se partage proprement : le sélecteur relit `Choices.Categories` à chaque
  ouverture et ne rend jamais « aucune » (`ForChoice`), ce qui garde la leçon sans liste déroulante liée à la vue.
- **Démonstration** : quatorze catégories de plus, imbriquées (Décennies › Années 80…, Genres › Électro › Club…, Bruitages › Ambiances,
  Pubs, une corbeille mise à part), pour montrer l'arbre.

**Écarté** : un `TreeView` Avalonia (son clavier et sa sélection ne suivent pas « ↓ puis Entrée » ni le filet de la ligne active, et il
aurait fallu un second modèle pour la recherche) ; une liste déroulante filtrée (illisible au-delà de quelques dizaines d'entrées, et c'est
elle qui perdait la catégorie) ; un ordre propre à l'éditeur (l'opérateur retrouve les dossiers de sa médiathèque).

Tests (`SequenceCategoryTreeTests`, headless, 12) : arbre et filtre du volet ; fenêtre d'ajout (recherche qui déplie, Entrée, ↓ ↓ Entrée,
« Toutes », bouton, Échap) ; double-clic et → ←  ; glisser du volet au rang du trait, en fin d'un autre bloc, sur « Ajouter un bloc »,
lâcher hors des blocs ; glisser une case par sa poignée vers un autre bloc ; clavier complet puis enregistrement relu (mêmes blocs, mêmes
catégories, positions renumérotées) ; nouvelle séquence construite au glisser et enregistrée ; source d'un titre tiré dans HORLOGES ;
filet de la ligne active et contraste AA des textes ; captures 1280 × 720 et 1600 × 900. Les tests qui lisaient la
liste déroulante lisent maintenant le bouton du choix.
