# La médiathèque

[English](mediatheque.md) · **Français**

La médiathèque est la base du serveur vue depuis le poste : un arbre de dossiers, une recherche
instantanée, des filtres rapides, et l'insertion en playlist au clavier ou par glisser-déposer. Elle s'ouvre par Ctrl+M, ou dépliée sous le LOG de la Programmation.

## Trouver

- **Recherche instantanée** (200 ms après la frappe) : Ctrl+F depuis toute la fenêtre, ↓ ou Entrée pour passer aux résultats, ↑ sur la
  première ligne pour revenir à la recherche, Échap efface la recherche puis ferme.
- **Arbre des dossiers** : seuls les dossiers du premier niveau s'affichent (« 1 MUSIQUE », « 2 HABILLAGE »…, triés
  comme dans mAirList) ; un chevron, ← / → ou un double-clic ouvre et ferme un dossier ; les dossiers ouverts sont retenus. Sélectionner un
  dossier montre aussi le contenu de ses sous-dossiers.
- **Catégories vides montrées, atténuées** (une station qui démarre a surtout des catégories vides, c'est là qu'on les remplit) ; décocher « Afficher les catégories vides » sous l'arbre les masque, le choix est retenu par le poste.
- **Filtres rapides** avec compteurs : Nouveautés, Récemment ajoutés, Fichier manquant, Non analysé, Jamais diffusé, et Hors diffusion seulement s'il reste des fiches hors diffusion .
- **Pastilles de nature** au-dessus des résultats : Tout, Musique, Jingles, Pubs, Infos, Voice tracks, Tapis, Flux, Commandes.

La liste se charge entièrement (première page, puis pages de 1 000 jusqu'à 10 000 lignes) : compteur exact, durée cumulée et tri dans la
barre d'état, tri instantané par clic sur n'importe quel en-tête.

## Lire une ligne

| Colonne | |
|---|---|
| Type, artiste, titre, album | album retiré en premier quand la place manque |
| Durée, intro, année | |
| Catégorie | la catégorie principale, écrite avec son chemin dans les listes de choix : « 8 BRUITAGES › arme » ; **AUSSI ICI** ou « +1 » pour un titre dans plusieurs catégories |
| Dernier passage, passages | |
| Ajouté | date d'ajout à la médiathèque ; un clic sur l'en-tête trie les plus récents ou les plus anciens d'abord |

États écrits sur la ligne : **MANQUANT** (le fichier est introuvable : la ligne ne s'insère pas), **SANS ANALYSE**, **PFL** (en
pré-écoute). Les colonnes secondaires disparaissent selon la largeur réelle, dans cet ordre : album, passages, année, dernier passage,
ajouté, catégorie, intro ; elles reviennent dans l'ordre inverse. « Ajouté » et la catégorie se voient dès 1 600 px de large. Le volet de détails
(repliable) montre durée d'antenne, intro / outro, niveau, dernier passage, diffusions, date d'ajout et fichier.

## Insérer et écouter

| Geste | Effet |
|---|---|
| **Entrée** | Insère la sélection **en suivant** dans la playlist (dans l'ordre affiché ; les fichiers manquants sont ignorés et comptés). |
| **Maj+Entrée** | Insère la sélection **en fin** de playlist. |
| **Glisser vers la playlist** | Insère à la position voulue (toujours dans la zone en attente). |
| **Ctrl+P** | Pré-écoute de la ligne au casque (démarre ou arrête ; aussi le bouton PFL). |
| **Espace** | Rien : à l'antenne, Espace est PLAY NEXT. |
| **Double-clic**, **F2** | [Fiche de l'élément](fiche-element.fr.md) de la ligne, résultat de recherche ou élément d'une catégorie. Le double-clic n'insère rien, ne pré-écoute pas et ne lance pas de glisser. |
| **Ctrl+E** | [Éditeur de cue](editeur-cue.fr.md). |
| **Ctrl+C** | Copie les chemins des fichiers. |
| **Suppr** | Supprime la sélection, fiche et fichier, définitivement (confirmation en rouge). |
| **Clic droit** | Insérer en suivant / en fin, pré-écouter, cue, fiche, copier le chemin, déplacer, ajouter aussi à une catégorie, supprimer. |

Dans la Programmation, la cible d'insertion devient l'heure sélectionnée du LOG (après la ligne choisie, ou en fin d'heure) ; l'en-tête le
dit (« Insertion vers : … »). Dans le volet Médiathèque du LOG, Entrée et Maj+Entrée insèrent dans l'heure ; un double-clic ou F2 sur un
élément ouvre sa fiche dans l'écran Médiathèque.

> [!NOTE]
> Un élément inséré hors de son [masque de diffusion](../programmation/masque-168h.fr.md) ou hors de sa période de validité passe quand même :
> le poste écrit « ATTENTION : hors masque de diffusion » après l'insertion. L'opérateur décide, la trace reste.

## Créer et supprimer une catégorie

Avec le droit « Classer » sur la station, le clic droit sur l'arbre et le menu « … » de l'en-tête proposent :

- **Nouvelle catégorie…** : code (court, unique), nom (le code s'il est vide), nature, couleur facultative. Entrée crée, Échap ferme. Si le serveur
  refuse (code déjà pris, couleur mal écrite), sa phrase s'écrit dans la fenêtre. La catégorie se crée vide, à la racine de l'arbre, et devient la
  catégorie choisie : on peut y déposer des fichiers tout de suite.
- **Supprimer la catégorie…** : seulement une catégorie **vide et que rien n'utilise**. Sinon le geste est grisé et la raison est écrite dessous :
  éléments encore rangés dedans (à déplacer ou supprimer d'abord), sous-catégories, horloge ou séquence qui y tire, racine de scan qui la donne par
  défaut. La suppression se confirme en rouge et ne touche aucun fichier.

> [!NOTE]
> Un serveur plus ancien que le contrat 1.25 ne sait pas supprimer une catégorie : le geste reste grisé et le dit (« ce serveur est trop ancien… »).
> La création, elle, marche dès le contrat 1.14.

## Dossiers

Un dossier (groupe « Dossiers » de l'arbre) est une sélection d'éléments : il ne change ni leur catégorie ni leurs fichiers, et un élément peut
être dans plusieurs dossiers. Avec le droit « Classer » :

- **Nouveau dossier…** (clic droit sur l'arbre, menu « … » de l'en-tête, ou bouton de la fenêtre « Déplacer vers… ») crée le dossier **dans le
  dossier sélectionné de l'arbre**, ou à la racine des dossiers si aucun dossier n'est sélectionné. Le titre de la fenêtre dit où
  (« Nouveau dossier dans « Été » »). Le nom est unique dans son dossier parent : deux sous-dossiers de dossiers différents peuvent porter le
  même nom.
- On y range des lignes en les glissant sur le dossier, ou par « Déplacer vers… ».
- **Déplacer un dossier** : glissez-le sur un autre dossier (il y entre), ou sur « Dossiers » (il passe à la racine) ; ou clic droit,
  **Déplacer le dossier vers…**, qui propose la racine et les autres dossiers. Le dossier part avec ses sous-dossiers et ses éléments ; les
  fichiers et les catégories ne bougent pas, et les horloges ou séquences qui tirent dans ce dossier continuent d'y tirer. Celles qui
  tirent dans un dossier **au-dessus** (l'ancien ou le nouveau : un dossier tiré compte ses sous-dossiers) perdent ou gagnent ses éléments : le
  poste le dit et demande confirmation avant de déplacer. Pendant le glisser, la
  phrase sous l'arbre dit ce que le dépôt fera, ou pourquoi il n'est pas possible : un dossier ne va ni dans lui-même ni dans un de ses
  sous-dossiers, et son nom doit être libre dans le dossier d'arrivée.
- **Supprimer le dossier…** retire le dossier, jamais ses éléments ; un dossier qui a des sous-dossiers ne se supprime pas (supprimez-les d'abord).

> [!NOTE]
> Les dossiers demandent un serveur au contrat 1.19 ; face à un serveur plus ancien, le poste écrit que le serveur est à mettre à jour.
> Déplacer un dossier demande le contrat 1.36 : face à un serveur plus ancien, « Déplacer le dossier vers… » est grisé, la raison écrite
> dessous, et un dossier glissé ne se dépose nulle part.

## Un titre dans plusieurs catégories

Un titre a **une catégorie principale** (celle de la colonne Catégorie : elle le range et donne ses règles de catégorie) et peut être **aussi**
dans d'autres catégories, sans copie du fichier. Chacune de ses catégories peut alors le tirer ; les séparations (même fichier, même titre, même
artiste, même album) restent comptées sur le titre : il ne passe pas plus souvent parce qu'il est dans deux catégories.

| Geste | Effet |
|---|---|
| **Clic droit › Ajouter aussi à…** | Choisir une catégorie (filtre au clavier, Entrée) : le titre y entre, il reste rangé où il est. |
| **Glisser sur une catégorie avec Ctrl** (Option sur Mac) | Même chose qu'« Ajouter aussi à… » ; sans la touche, la catégorie remplace la précédente (« Déplacer »). |
| **Clic droit › Retirer de « … »** | Dans une catégorie, pour une ligne marquée **AUSSI ICI** : elle quitte cette catégorie et reste dans sa catégorie principale. Une ligne rangée ici ne se retire pas : on la déplace. |
| **Ctrl+Z** | Défait le dernier ajout ou retrait fait depuis la liste, comme un déplacement. |
| **Dans la fiche** (F2) | Une [étiquette](fiche-element.fr.md#les-étiquettes---aussi-dans-) par catégorie secondaire : **✕** la retire, **+ Ajouter une catégorie** en ajoute une (proposée au fil de la frappe). |

Dans une catégorie, un titre qui y est par une catégorie secondaire porte la marque **AUSSI ICI** à côté du nom de sa catégorie principale ;
ailleurs, « +1 » (ou « +2 »…) suit le nom, et l'infobulle liste les autres catégories. Dans l'arbre, « 15 + 1 » se lit : 15 titres rangés dans la
catégorie, 1 titre rangé ailleurs qui y est aussi. La [fiche](fiche-element.fr.md) les montre en étiquettes sous la catégorie principale.

Déplacer un titre vers une de ses catégories secondaires en fait sa catégorie principale ; l'ancienne ne devient pas secondaire. Une catégorie
qui contient des titres en catégorie secondaire ne se supprime pas : il faut d'abord les en retirer. Un jingle n'entre pas dans une catégorie
de musique (ni l'inverse) ; un flux, une commande ou un voice track n'entrent dans aucune autre catégorie.

**Règles de rotation et plafonds.** Un titre garde **les règles de sa catégorie principale**, quelle que soit la catégorie qui le tire :
séparations, budget et **plafond par heure**. Conséquence à connaître : un titre rangé dans « Courant » et tiré par « Danse » **ne compte pas**
dans le plafond par heure de « Danse » (il compte dans celui de « Courant »). Si « Danse » a un plafond de 3 par heure, une heure peut donc
contenir 3 titres rangés dans « Danse » plus des titres d'autres catégories tirés par ses créneaux. Pour limiter le nombre de passages d'une
couleur, réglez plutôt le nombre de créneaux de l'horloge.

**Changer la nature d'un titre** (le déplacer dans les jingles, ou changer son type dans la fiche) retire ses catégories secondaires d'une autre
nature : un jingle ne reste pas dans une catégorie de musique. La phrase du geste, ou la fiche, dit lesquelles sont parties ; Ctrl+Z sur un
déplacement ne les remet pas.

> [!WARNING]
> Un poste plus ancien (avant le contrat 1.33) qui **annule** (Ctrl+Z) le déplacement d'un titre vers une de ses catégories secondaires remet bien
> sa catégorie principale, mais la catégorie secondaire est **perdue, sans avertissement**. Mettez les postes à jour ; un poste à jour la remet.

> [!NOTE]
> Il faut un serveur au contrat 1.33 : face à un serveur plus ancien, aucun de ces gestes n'est proposé, la liste ne montre que la catégorie
> principale, et un glisser avec Ctrl ne déplace rien (le poste dit que le serveur est trop ancien).

## Préférences

Tri, volet de détails, largeur du volet gauche, ordre et largeurs des colonnes sont gardés par poste dans
`%LocalAppData%\RadioPlayout\media-browser.json`. Le fichier ne retient pas quelles colonnes se voient : cela se recalcule sur la largeur
de la fenêtre. Un poste qui avait déjà rangé ses colonnes garde son ordre et ses largeurs, et voit lui aussi « Ajouté » quand la place le permet.

Voir aussi : [Ajouter et supprimer des fichiers](ajout-suppression.fr.md). Décisions : [ADR-0006](../../adr/0006-schema-mediatheque-multi-stations.fr.md),
[ADR-0034](../../adr/0034-passe-ux-cue-mediatheque.fr.md), [ADR-0035](../../adr/0035-mediatheque-ajout-depuis-le-poste.fr.md).
