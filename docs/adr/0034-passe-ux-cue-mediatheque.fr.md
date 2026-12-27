# ADR-0034 — Passe UX : éditeur de cue et médiathèque à la mAirList

[English](0034-passe-ux-cue-mediatheque.md) · **Français**

> [!NOTE]
> Décision écrite pour le premier poste studio, remplacé depuis par le poste Avalonia (`src/Client/Radio.Client.Desktop`). Les choix d'ergonomie valent toujours ;
> les fichiers, contrôles et classes cités ici peuvent avoir changé de nom ou disparu.

**Date** : 2026-09-22 · **Statut** : accepté · **Origine** : retour de l'exploitant en télécommande sur le serveur d'essai (« les boutons Fermer ne
fonctionnent pas, il faudrait grandement améliorer l'UX de cue, médiathèque, les clocks » ; « sur le cue, il faut voir où on en est de
lecture »). Volet horloges / grille : ADR-0033.

## Contexte
Après la migration mAirList (ADR-0032) le client sert pour la première fois sur une vraie médiathèque (8 800 éléments) et de vrais marqueurs.
Les écrans avaient été construits pour prouver le moteur, pas pour une régie : boutons « Fermer » inertes (`IsCancel` ne ferme que les
fenêtres modales, or elles sont ouvertes par `Show()`), éditeur de cue à la souris seule et sans tête de lecture visible, médiathèque
paginée sans tri ni filtres, une action par clic. L'exploitant vient de mAirList : il attend un poste dense, au clavier, sans dialogue.

## Décision
- **Fermeture** : gestionnaire de classe dans `App` (tout bouton `IsCancel` ferme sa fenêtre après le traitement normal) et, dans chaque fenêtre
  refondue, une commande de fermeture explicite (arrêt de la pré-écoute, confirmation si non enregistré). Échap ferme les fenêtres secondaires
  sans état ; la fenêtre Programmation garde Échap pour désélectionner (ADR-0033).
- **Éditeur de cue** (`CueEditorViewModel` sans interface, `WaveformEditor`) : modèle « curseur puis touche » — le curseur se place au clic, à la
  molette ou aux flèches (±10 ms, Maj ±100 ms, Ctrl 1 s), puis une lettre pose le marqueur (I O S N R H J L A F), Suppr rend
  l'automatique, Ctrl+Z annule pas à pas (200 niveaux, un glisser = un pas), Ctrl+S enregistre, **Entrée enregistre et ferme**. La table des
  gestes est unique (`BuildKeyMap`) et génère le panneau RACCOURCIS. Chaque ligne porte un champ `mm:ss.mmm` éditable (`CueTime`), ◉ « poser au
  curseur », → curseur, « écouter » comme à l'antenne (3 s avant un segue / outro jusqu'au cue-out), AUTO / EFFACER et son erreur de cohérence
  (`CueRules` inchangé). **Tête de lecture** : trait, triangle et temps dans la règle, suivie à chaque tic de l'horloge UI depuis la position
  de la pré-écoute (`ICueStore.PositionMs`), défilement automatique à 90 % de la fenêtre. Forme d'onde : enveloppe des pics en miroir mise en
  cache, vue d'ensemble glissable, zones intro / hook / boucle / outro / segue, rampe de fondu, grille 5 s / 1 s, étiquettes sur deux rangées.
  En-tête : LUFS, ReplayGain, durée du fichier, durée effective, fondu de sortie, fondu de hook, gain.
- **Médiathèque** (`MediaBrowserViewModel`) : recherche instantanée (200 ms, Ctrl+F, ↓ / Entrée vers les résultats), **chargement complet**
  (première page puis pages de 1 000 jusqu'à 10 000 lignes) pour trier et compter localement — le tri par en-tête et les filtres rapides
  (Nouveautés, Récemment ajoutés, Fichier manquant, Non analysé, Jamais diffusé) sont instantanés ; sélection multiple (Entrée = en suivant,
  Ctrl+Entrée = en fin, fichiers manquants ignorés et comptés), double-clic = pré-écoute avec badge PFL sur la ligne, menu contextuel (insérer,
  pré-écouter, éditeur de cue, détail, copier le chemin), bandes de couleur par catégorie et par type comme la playlist, états écrits MANQUANT /
  SANS ANALYSE. Préférences du poste (tri, colonnes, volets) dans `%LocalAppData%\RadioPlayout\media-browser.json`.
- **Méthode** : trois lots implémentés en parallèle dans des copies de travail isolées (cue, médiathèque, programmation), chacun relu par un
  second relecteur (compilation 0 avertissement, tests, câblage réel de chaque promesse, ressources de skin) et corrigé avant fusion ; fusion sans
  conflit hors README. Les fichiers partagés (`App`, `MainWindow`, convertisseurs communs, skins, contrats, serveur) n'ont pas été touchés par
  les lots : les convertisseurs propres à un écran vivent dans un fichier à son nom.

## Écarté
- **Glisser-déposer de la médiathèque vers la playlist** : la playlist n'a pas de cible de dépôt aujourd'hui ; Entrée / Ctrl+Entrée et le menu
  contextuel couvrent l'usage. À faire quand la playlist deviendra cible de dépôt (réordonnancement compris).
- **Pagination serveur pour le tri** : 10 000 lignes tiennent en mémoire côté poste et le tri local répond sans aller-retour ; au-delà, « Charger
  la suite » reste explicite.
- **Échap pour fermer la fenêtre Programmation** : elle porte un état non enregistré et Échap y sert déjà (ADR-0033).

## Conséquences
- `CueTime`, `CueKeyGestures` / `BuildKeyMap`, `WaveformEditor` (API conservée pour le mode compact des decks + `FadeOutMs`, `ScrubCommand`,
  `DragEndedCommand`, `CenterViewCommand`), `MediaBrowserSettings`, `MediaBrowserConverters`, `ProgrammingConverters`, `ClockEditorPanel`,
  `ClockTimelineControl`, `ClockPlanner` (ADR-0033).
- Tests client : 162 → 245 (clavier du cue, fumée de la fenêtre rendue hors écran, médiathèque réécrite, éditeur d'horloges).
- Changements de sens à connaître : dans le cue, Entrée enregistre et ferme (ne pose plus), l'écoute intro / segue / fin passe sur Ctrl+I /
  Ctrl+O / Ctrl+E, le zoom sur marqueur sur Z.

## Complément du 2026-09-24 — fenêtres outils responsives (médiathèque, fiche, éditeur de cue, éditeur de mix, voice track, piges)

**Origine** : L'exploitant, « gros rework sur le fait que chaque fenêtre doit être responsive ». Les fenêtres étaient dessinées pour un écran
1920 × 1080 (largeurs fixes en pixels, `StackPanel` horizontaux qui débordent, aucun point de rupture) : sur un portable 1366 × 768 ou un écran
à 125–150 %, des boutons étaient coupés, des colonnes disparaissaient sans défilement, des panneaux se chevauchaient. Ce complément couvre les
six fenêtres outils (groupe C) ; l'antenne, la connexion, les paramètres et l'aide (groupe A) et la programmation (groupe B) suivent le même contrat.

**Contrat commun**
- Trois classes de taille sur la largeur de la fenêtre : **Compact** (< 1 280 px), **Regular** (1 280–1 799), **Wide** (≥ 1 800). Elles sont
  portées par une propriété attachée héritée posée sur la fenêtre et recalculée à chaque changement de taille ; les vues ne font que des
  `DataTrigger` dessus. En attendant la propriété partagée `Responsive.SizeClass` du groupe A, le groupe C utilise sa copie locale
  `Services/ResponsiveToolsLocal.cs` (`ResponsiveTools.SizeClass`, `ResponsiveTools.Track="True"` sur la fenêtre, enum `ToolsSizeClass`) : la
  liaison est écrite en toutes lettres dans chaque déclencheur (`{Binding Path=(svc:ResponsiveTools.SizeClass), RelativeSource={RelativeSource
  AncestorType=Window}}`), un remplacement textuel suffira après la fusion. Le framework refuse un `Binding` comme ressource partagée : c'est pour cela
  que la liaison est répétée plutôt que factorisée.
- Chaque fenêtre : `MinWidth` 800, `MinHeight` 520, `ResizeMode="CanResize"`, position et taille mémorisées (`WindowPlacement`) puis
  **ramenées dans la zone de travail de l'écran** (`ResponsiveTools.FitToWorkArea`, appelé juste après `WindowPlacement.Restore` : une fenêtre
  mémorisée sur un 27 pouces ne s'ouvre pas plus grande qu'un portable, et les minimums eux-mêmes sont bornés par l'écran).
- Disposition en `Grid` étoilé et `DockPanel` seulement ; plus de largeur fixe pour une zone de contenu (les pixels fixes restent pour les icônes,
  pastilles, puces, vumètres et champs courts) ; les barres d'outils passent à la ligne (`WrapPanel`) ou se replient derrière « ⋯ » ; tout
  texte long se tronque (`CharacterEllipsis`) ou se replie ; les listes défilent verticalement, jamais horizontalement.
- **Compact** cache les rappels de raccourcis écrits sur les boutons (les touches et les infobulles restent), les sous-titres d'en-tête et les
  légendes ; les volets latéraux s'empilent ou deviennent des tiroirs ; les libellés se raccourcissent. **Regular** = la disposition d'avant,
  resserrée. **Wide** ajoute des lignes ou des colonnes, jamais du vide.
- Tests : `tests/Radio.Client.Tests/Responsive/` — `ResponsiveAssertTools` (rendu hors écran à une taille ; aucun élément visible ne dépasse la
  zone cliente de plus de 1 px, et sous un `ScrollViewer` sans défilement horizontal aucun élément ne dépasse la fenêtre de défilement en largeur ;
  contrôles clés visibles) et `ResponsiveToolsSmokeTests` (chaque fenêtre à 800 × 520, 1024 × 640, 1280 × 720, 1366 × 768, 1920 × 1080 et
  2560 × 1440 dans chaque skin du catalogue, avec les vérifications propres à chaque classe ; le garde-fou est lui-même testé sur des
  dispositions qui débordent).

**Par fenêtre**
- **Médiathèque** (`MediaBrowserPanel`, aussi sous l'éditeur de log) : sous 1 100 px de large le volet FILTRES RAPIDES / CATÉGORIES devient un
  **tiroir** au-dessus de la liste (bouton « Filtres » dans la ligne de recherche ; un clic dans l'arbre, sur un filtre, Entrée / → ou Échap le
  referment ; les flèches y naviguent sans le fermer) ; la largeur du volet reste mémorisée. Les colonnes **artiste, titre, album, catégorie se
  partagent la largeur restante** au prorata de leurs largeurs courantes, jamais sous leur minimum (une colonne tirée à la main garde sa part) ;
  en Compact les colonnes **album, année et ajouté sont retirées** (elles reviennent à leur place, la disposition mémorisée les conserve). Ligne
  de recherche : compteur et tri à côté du champ, pastilles de type sur une seconde ligne en Compact, « Détails » / « Charger la suite » /
  « Actualiser » à droite. Volet de détails en paires « libellé : valeur » qui se réorganisent selon la largeur, **à droite de la liste en Wide**
  (plus de lignes visibles), dessous sinon, chemin du fichier masqué en Compact (à 800 × 520 avec le volet et la bande IMPORTS ouverts, la
  liste cède la place : c'est le volet qui se replie d'un clic, pas la bande). Bande IMPORTS : en-tête et ligne
  de saisie en `WrapPanel`, colonne catégorie retirée et barre plus courte en Compact, liste plafonnée (60 px en Compact). Barre d'actions :
  EN SUIVANT · EN FIN · PFL · Cue · Fiche en `WrapPanel` ; AJOUTER DES FICHIERS…, AJOUTER UN DOSSIER…, Corbeille / Restaurer **en ligne seulement
  en Wide**, sinon derrière « ⋯ » (Ctrl+Maj+A et Suppr restent) ; le statut se tronque au milieu, la sélection reste à droite.
- **Fiche** (`MediaDetailWindow`) : sections en colonne à gauche (Regular, Wide) ou en **bandeau au-dessus** (Compact) ; formulaires en blocs
  « libellé au-dessus du champ » répartis dans une grille uniforme à 2 colonnes (Regular), 1 (Compact) ou 3 (Wide) ; historique à colonne NOTE
  plus large ; pied en `WrapPanel`.
- **Éditeur de cue** : l'état du transport (« Téléchargement… », « Pré-écoute indisponible : … ») est écrit **dans la ligne de titre** ; le zoom
  fait partie de la **ligne d'options** avec le fondu et le gain (les trois groupes passent à la ligne quand la largeur manque) ; en Compact les
  boutons de transport et de marqueurs sont plus bas (56 px) et les segments plus étroits ; le volet « Avancé » est une **ligne étoilée plafonnée**
  (300 px, 220 en Compact : 3 parts pour l'onde, 2 pour le volet) dont tout ce qui est sous l'en-tête défile, hook et boucle compris. L'onde
  garde ≥ 45 % de la hauteur dès 1024 × 640 (ADR-0036), ≥ 40 % au minimum absolu 800 × 520.
- **Éditeur de mix** : les cinq poignées se partagent la largeur (grille uniforme) avec des libellés courts en Compact (« 1 · DÉPART »,
  « 3 · FONDU S. », nom complet en infobulle) ; transport et réglage fin en `WrapPanel` ; la phrase des gestes et les raccourcis écrits
  disparaissent en Compact ; les titres se tronquent.
- **Voice track** : une seule grille ; en Regular et Wide le gros compteur (72 px) est à droite du bandeau d'étapes et le micro à droite de la
  ligne de temps ; en **Compact le bandeau prend toute la largeur (il passe à la ligne), la ligne de temps aussi, et le compteur (38 px, sur une
  ligne : libellé, valeur, seconde valeur) et le micro (barre de 64 px, puces GATE / COMP à côté) sont amarrés dessous dans une bande**. Les titres
  A / B se tronquent, la mention du placement disparaît en Compact. La ligne de temps garde ≥ 45 % de la hauteur pendant la prise à toute taille,
  et dès 640 px de haut une fois la prise terminée (le calage prend une bande).
- **Piges** : en Compact la colonne des journées se replie et la **journée se choisit dans une liste déroulante** au-dessus de la grille ; les
  cases-heures sont plus basses (taille et état sur une ligne quand la case est large) et la grille **défile** si la hauteur manque (elle grandit
  sinon) ; la boîte RÉTENTION / QUALITÉ se replie derrière « Rétention et qualité ▸ » ; libellés courts (« LA JOURNÉE », « DOSSIER ») ; colonne
  des journées plus large et bande des téléchargements plus haute en Wide.

**Écarté**
- Défilement horizontal : jamais (colonnes retirées ou partagées, `WrapPanel`, troncature).
- `SizeToContent` hors dialogues modaux ; `Viewbox` sur du texte (illisible, contraire à l'échelle typographique).
- Dupliquer les éléments par classe de taille : un seul compteur, un seul micro, un seul volet de détails, déplacés par des déclencheurs sur
  `Grid.Row` / `Grid.Column` / `Grid.ColumnSpan` (les noms restent uniques pour les tests et l'automatisation ; attention, un `Grid.Column` posé
  en attribut l'emporterait sur le déclencheur : la valeur de base est dans le style) ; le tiroir de la médiathèque est le seul cas piloté en
  code-behind (colonnes de grille et séparateur).
- Le badge d'état du transport du cue sous le transport en Compact (une ligne de plus) : il est dans la ligne de titre à toute taille.

**Conséquences**
- `Services/ResponsiveToolsLocal.cs` (à remplacer par la propriété partagée après la fusion) ; `MediaBrowserPanel` (tiroir, colonnes retirées,
  `FitColumns`, menu « ⋯ ») ; XAML des six fenêtres ; `Responsive/ResponsiveAssertTools.cs` et `Responsive/ResponsiveToolsSmokeTests.cs`.
- Limites connues : hébergée sous l'éditeur de log, la médiathèque suit la classe de la fenêtre hôte (le panneau la met en suivi au chargement) ;
  la classe est calculée sur la largeur extérieure de la fenêtre (client + bordures), sur celle du contenu hors écran ; la zone de travail des
  écrans secondaires n'est pas connue avant l'affichage (une fenêtre mémorisée hors de l'écran principal est bornée à l'écran virtuel).

## Complément du 2026-10-01 — refonte 2026-10, lot D (audit §§ 11 et 12 ; détail dans l'ADR-0022, complément lot D)
- **Médiathèque** : pastilles et arbre en français, sans doublons (`VisibleNodes`) ; lignes neutres + `TypeChip` ; cible écrite dans
  l'en-tête ; colonnes secondaires retirées selon la largeur réelle (`DropOrder`, `ColumnsToDrop`) et non plus selon la classe de taille ;
  barre du bas dans l'ordre du pied commun, « ⋯ » à toutes les tailles. Touches : Espace ne fait plus rien, pré-écoute Ctrl+P, « en fin »
  Maj+Entrée (Ctrl+Entrée abandonné), F1.
- **Fiche** : sections Identité · Antenne · Diffusion · Fichier · Historique ; champs à la largeur de leur contenu (`WrapPanel`) ; marqueurs
  en lecture, l'éditeur de cue pour les changer ; dates au calendrier ; « Mettre à la corbeille… » en casse de phrase dans « ⋯ » ;
  confirmation à la fermeture seulement si une modification serait perdue.

## Complément du 2026-11-17 — le double-clic ouvre la fiche
- **Poste Avalonia, Médiathèque** (résultats de recherche, éléments d'une catégorie) : double-clic = fiche de la ligne double-cliquée
  (`MediaBrowserViewModel.OpenRowDetailCommand`, comme F2), et non plus pré-écoute. Rien ne s'insère ; le second appui d'un double-clic
  (`ClickCount > 1`) n'arme pas le glisser, même si la souris bouge avant le relâchement.
- **Volet Médiathèque du LOG** : double-clic ou F2 → `ProgrammingScreenViewModel.OpenMediaSheet` (posé par la coquille) : l'écran
  Médiathèque s'ouvre sur la fiche ; rien ne s'insère dans l'heure.
- **Inchangé** : Entrée / Maj+Entrée insèrent, Ctrl+P et le bouton PFL pré-écoutent, le glisser insère ou range. Les listes de choix
  (son d'une case, « Ajouter » de la playlist, « Déplacer vers… ») gardent le double-clic qui valide. L'ancien poste n'est pas modifié
  (`PflRowCommand` reste pour lui).
- Tests : `DoubleClickSheetTests` (Radio.Client.Desktop.Tests).

## Complément du 2026-12-01 — la colonne « Ajouté » visible par défaut
- **Constat** : « Ajouté » ouvrait `DropOrder` ; elle se retirait dès que la grille manquait de largeur, soit à 1 600 comme à 1 920 px, et le
  tri par date d'ajout (clic sur l'en-tête) restait introuvable.
- **Décision** : `DropOrder` = album, passages, année, dernier passage, **ajouté**, catégorie, intro, et « Ajouté » passe de 104 à 92 px (la
  date entière y tient). La catégorie reste après « Ajouté » : elle porte la marque AUSSI ICI. Mesuré sans affichage :
  « Ajouté » et catégorie visibles dès 1 600 px de fenêtre ; à 1 536 px la catégorie seule ; à 1 366 px et moins ni l'une ni l'autre.
- **Dispositions déjà enregistrées** : `media-browser.json` garde l'ordre et les largeurs, pas la visibilité, qui se recalcule. Un poste qui a
  déjà rangé ses colonnes garde donc son ordre et ses largeurs, et voit « Ajouté » quand la place le permet ; on ne réécrit pas son fichier.
  Seule exception : une largeur mémorisée de 104 px pour « Ajouté » est l'ancienne largeur par défaut, enregistrée alors que la colonne était
  retirée dès l'ouverture, donc jamais choisie (`LegacyAddedWidth`) ; elle cède la place aux 92 px. Une autre largeur réglée à la main est
  gardée. L'ancien poste, qui lit le même fichier, n'est pas modifié.
- **Colonne écrasée, aller-retour de la fenêtre** : la grille ne répartit pas d'elle-même la place entre les colonnes étoilées (artiste,
  titre) quand des colonnes partent ou reviennent, et ne les ramène pas à leur minimum : elle écrasait la dernière colonne fixe (intro à 20 px à
  1 280 px, déjà sur main), et un aller-retour 1 920 → 1 280 → 1 920 ne ramenait pas les mêmes colonnes. Désormais, à chaque ajustement, les parts
  étoilées repartent de leurs parts de référence (celles de la vue, ou de la disposition mémorisée) et sont converties en largeurs qui respectent
  les minimums (`StarTargets` : une colonne qui tomberait sous son minimum y est fixée, les autres se partagent le reste). Filet : après la mise
  en page, une colonne fixe rendue trop étroite fait retirer la colonne secondaire suivante (`DropSqueezed`), **jamais l'intro**.
- **Réglage à la main** (seconde relecture) : un artiste ou un titre élargi à la poignée de l'en-tête devient la nouvelle référence (au
  relâchement sur l'en-tête, si une largeur étoilée a bougé), et sa largeur compte pour décider ce qui tient : quand la fenêtre change de
  largeur, des colonnes secondaires partent plutôt que de rétrécir le titre réglé. Le réglage tient toute la session, comme avant, et la
  largeur rendue est mémorisée à la fermeture.
- Tests : `AddedColumnTests` (Radio.Client.Desktop.Tests).
