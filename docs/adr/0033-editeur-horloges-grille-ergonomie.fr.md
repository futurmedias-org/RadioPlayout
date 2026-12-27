# ADR-0033 — Éditeur d'horloges dans le client et ergonomie mAirList de la grille

[English](0033-editeur-horloges-grille-ergonomie.md) · **Français**

> [!NOTE]
> Décision écrite pour le premier poste studio, remplacé depuis par le poste Avalonia (`src/Client/Radio.Client.Desktop`). Les choix d'ergonomie valent toujours ;
> les fichiers, contrôles et classes cités ici peuvent avoir changé de nom ou disparu.

**Date** : 2026-09-22 · **Statut** : accepté · **Origine** : retour de l'exploitant sur l'UX des écrans de programmation (« boutons Fermer inertes,
UX de la grille et des horloges à revoir »), pratiques de l'éditeur de modèles d'heure et de l'affectation du scheduler de mAirList

## Contexte
Les horloges (structure d'une heure : créneaux `Pick`, `Item`, `Template`, `Marker`, `Fill`, `AdBreak`, `AutoHook`) n'étaient éditables que par
la CLI (`program …`) et la migration mAirList ; le client ne savait que les affecter dans la grille. La grille elle-même demandait un clic par
case puis un bouton AFFECTER, sans clavier, sans glisser, sans menu contextuel, et sans dire ce que contenait une horloge. Enfin, les boutons
« Fermer » des fenêtres secondaires portaient `IsCancel="True"` : ce mécanisme ne ferme que les fenêtres ouvertes par `ShowDialog()`, or ces
fenêtres sont ouvertes par `Show()` — le bouton ne faisait rien.

## Décision
- **Onglet HORLOGES** dans la fenêtre Programmation (`ClockEditorPanel`, `ClockEditorViewModel`), après RÈGLES pour ne pas décaler les index
  d'onglets utilisés au lancement (`--grid`, `--sequences`…) ; la grille ouvre une horloge (« Modifier l'horloge… », menu contextuel) et
  l'éditeur renvoie à la grille ; un enregistrement d'horloge rafraîchit la grille (noms, couleurs, légende, infobulles).
- **Tout s'édite en ligne**, sans dialogue : nature, catégorie / séquence / bloc, élément fixe (recherche de médiathèque dépliée sous la
  rangée : Entrée prend le premier résultat), libellé, timing (enchaîné / H / S), offset, borne « jusqu'à », plafond ; code, nom, couleur
  (champ + palette), liste et notes de l'horloge en tête. Clavier : Ins insère un titre tiré après la sélection (même catégorie), Ctrl+D
  duplique, Suppr retire (sans confirmation : Annuler rend tout tant que rien n'est enregistré), Alt+↑/↓ déplace, Ctrl+S enregistre, F2
  renomme ; glisser-déposer par la poignée ⋮⋮. Retirer un créneau ou en déplacer un ne demande rien ; supprimer une horloge, si.
- **Compteur de temps** (`ClockPlanner`, pur, testé) : chaque créneau reçoit une durée planifiée — élément fixe : durée d'antenne réelle
  (cue-out − cue-in, lue dans la médiathèque), tirage : **moyenne d'antenne de la catégorie** (200 premiers éléments, calculée à la demande),
  sinon 3:30 ; bloc de séquence : nombre de catégories du bloc × 3:30 ; remplissage : jusqu'à sa borne, sinon le prochain repère ou créneau à
  heure fixe / souple (même règle que le générateur), sinon la fin de l'heure ; écran : 30 s par spot ; extraits : 8 s par titre. Les repères
  et heures fixes déplacent le curseur : **trou** (ambre) ou **débordement** (rouge) écrits ; une heure souple en retard attend sans couper.
  Total comparé à la cible : 60:00 pour la liste principale, `TargetMs` de la liste pour un écran (sans cible = total seul), tolérance 30 s
  comme le générateur : badge À L'HEURE / MANQUE / DÉBORDE toujours libellé.
- **Vue de l'heure** (`ClockTimelineControl`, dessin direct) : segments proportionnels à la durée planifiée dans la couleur de la catégorie
  (tirage, remplissage) ou de la nature, libellé et durée écrits (≈ = estimée), repères en traits ambre, trous / débordements hachurés,
  cible en pointillé, fin planifiée en vert, manque ou dépassement final écrit ; clic = sélection du créneau ; infobulle par segment. Légende
  des natures avec explication en français (aussi en infobulle des listes déroulantes et des boutons « + »).
- **Grille** : clic = une case, glisser = rectangle, Ctrl+clic = ajouter, Maj+clic = étendre depuis l'ancre, flèches / Maj+flèches déplacent
  ou étendent une **case courante** (liseret pointillé), Entrée = AFFECTER, Suppr = effacer, Échap = désélectionner, Ctrl+A = tout, Ctrl+S
  = enregistrer ; **mode PINCEAU** (Ctrl+B, bandeau ambre) : clic ou glisser affecte directement l'horloge + séquence choisies, sans passer
  par la sélection ; **clic droit** = menu (Affecter, Séquence seule, Effacer, Copier la journée, Coller la journée, Modifier l'horloge) sur
  la case cliquée ; **presse-papiers de journée** (Ctrl+C / Ctrl+V, toutes rotations) en plus de la copie par listes ; **légende des
  horloges** (couleur, code, nom, nombre de cases sur la couche affichée, résumé) : clic = pinceau ; **infobulle de case** = jour, heure,
  horloge, séquence, puis « n créneaux · ≈ mm:ss planifié · à l'heure / manque / déborde ». Rotations et exceptions inchangées.
- **Fermeture** : le bouton Fermer de la fenêtre Programmation appelle `Close()` ; la fermeture (bouton, croix, Alt+F4) demande confirmation
  quand la grille, une horloge, une séquence ou une campagne n'est pas enregistrée (`LogEditorViewModel.ConfirmClose`). Les gestes sans
  modificateur du log (« R » = nouveau tirage, Suppr = retirer) sont posés sur la liste du LOG et non sur la fenêtre : posés sur la fenêtre,
  ils se déclenchaient en tapant dans les champs des autres onglets (un `TextBox` ne marque pas une lettre comme traitée).
- **Raccourcis des horloges** : Alt+↑/↓ et Ins sont traités en `PreviewKeyDown` du panneau, sinon un `ComboBox` focalisé ouvrait sa liste
  sur Alt+↓ et un `TextBox` basculait en refrappe sur Ins ; la liste déroulante ouverte garde ses flèches. Les raccourcis de la grille
  (Suppr, Échap, Ctrl+A / C / V) sont au niveau du panneau, la zone des cases prend le focus à l'ouverture de l'onglet, et la légende des
  horloges est triée par code (un tri par nombre de cases faisait sauter les entrées sous la souris pendant la peinture).
- **API client** : `ILogStore.SaveClockAsync` / `DeleteClockAsync` (membres par défaut, implémentés par l'API REST existante `PUT/DELETE
  …/clocks` et par le bouchon de démonstration, dont les horloges ont désormais des créneaux réalistes).

## Écarté
- Un dialogue modal par créneau (comme la fiche mAirList) : casse le rythme d'édition ; tout tient sur une rangée, la recherche de
  médiathèque se déplie en place.
- Une durée moyenne de catégorie côté serveur : demanderait un contrat et une agrégation ; la moyenne sur 200 éléments suffit à un
  compteur de temps et reste marquée « ≈ ».
- Placer HORLOGES avant GRILLE : `App.xaml.cs` et les tests indexent les onglets par position ; l'aller-retour par boutons compense.
- Peindre au clic simple sans mode : un clic malheureux réaffecterait une case ; le mode PINCEAU est explicite, écrit en ambre, et Ctrl+B
  le bascule.

## Limites connues
- Les durées d'éléments fixes et les moyennes de catégories viennent de la médiathèque du client (`IMediaStore`) : sans elle (poste sans
  droits, bouchon), les estimations par défaut s'appliquent et sont marquées « ≈ ».
- Un bloc de séquence dont la séquence vient de la grille (non imposée) est estimé à 3 titres : l'éditeur ne sait pas quelle séquence
  l'heure recevra.
- Échap ne ferme pas la fenêtre Programmation (son bouton Fermer n'est plus `IsCancel` : il appelle `Close()` et passe par la confirmation),
  alors que les autres fenêtres secondaires se ferment par Échap grâce au gestionnaire de classe de `App.xaml.cs`. Assumé : l'éditeur porte
  un état non enregistré et Échap y sert déjà (désélection dans la grille, repli de la recherche d'élément).
- Dans l'onglet GRILLE, Entrée et les flèches n'agissent que quand la zone des cases a le focus (pris à l'ouverture de l'onglet et au clic) ;
  Suppr, Échap, Ctrl+A / C / V agissent depuis toute la zone de l'onglet sauf dans un champ texte, qui les consomme.

## Complément du 2026-09-24 — fenêtres de programmation responsive

**Origine** : retour de l'exploitant (« gros rework sur le fait que chaque fenêtre doit être responsive ») : la fenêtre Programmation et le dialogue
Générer étaient dessinés pour 1920 × 1080 (colonnes de 308 / 339 px, barres d'actions de 1 600 px, rangée de créneau de 1 230 px au minimum) ;
sur un portable 1366 × 768 ou un écran à 125–150 % les colonnes se chevauchaient, la barre d'actions était coupée et la grille ne s'étirait pas.

### Décision
- **Contrat commun aux trois groupes** : MinWidth / MinHeight déclarés (Programmation 1024 × 640, Générer 800 × 520), `ResizeMode=CanResize`,
  position mémorisée conservée mais **ramenée dans la zone de travail** à l'ouverture (`ResponsiveProg.FitToWorkArea` : jamais plus grand que
  `SystemParameters.WorkArea`, une position mémorisée entièrement sur un second écran plus grand est gardée) ; plus aucune largeur fixe pour une
  région de contenu (Grid étoilé + Min / Max, DockPanel, WrapPanel), pixels fixes réservés aux icônes, pastilles, puces et au rail des heures ;
  tout texte long se tronque (`CharacterEllipsis`) ou se replie ; les listes défilent verticalement ; **aucun défilement horizontal** (les colonnes
  du LOG se partagent la largeur : `ResponsiveProg.FitColumns` / `StarWidth` sur les `GridViewColumn`, qui n'ont pas de largeur étoilée).
- **Classe de taille** : `ResponsiveProg.SizeClass` (propriété attachée héritée, copie locale du groupe dans `Services/ResponsiveProgLocal.cs` ;
  le lead la remplace par `Responsive.SizeClass` partagée après la fusion) — **Compact** < 1280 px de fenêtre, **Regular** 1280–1799, **Wide**
  ≥ 1800. La fenêtre la tient à jour (`ResponsiveProg.Track="True"`), les vues la lisent par `DataTrigger` sur
  `(local:ResponsiveProg.SizeClass)` lié à la fenêtre (RelativeSource AncestorType=Window), y compris sur les `ColumnDefinition` /
  `RowDefinition` (largeurs étoilées, 0 ou fixes selon la classe) et sur `Grid.Row` / `Grid.Column` (un même panneau change de place).
  Les styles communs (`Prog.Responsive.Hint` masqué en Compact, `Hint.Wide` écrit seulement en Wide, `Button.WideOnly` / `NotCompact` /
  `NotWide`, `ToggleButton.CompactOnly` / `NotWide`, `Panel.CompactOnly` / `NotCompact`, `Element.*`, `TabHeader`) vivent dans
  `Themes/ProgResponsive.xaml`, fusionné par chaque vue du groupe ; les jetons dans `Tokens.xaml` (`Prog.Responsive.*`).
- **Fenêtre Programmation** : en-tête en WrapPanel (deux rangées quand il le faut), indices de raccourci des boutons de navigation écrits en
  Wide seulement, « Actualiser » en icône + infobulle sous Wide ; barre d'actions à trois zones (boutons d'antenne, statut tronqué, actions) —
  Importer / Exporter écrits en Wide, sinon dans le menu **« ⋯ »** (Regénérer l'heure y entre aussi en Compact) ; les sous-libellés des boutons
  d'antenne (« R · nouveau tirage ») disparaissent en Compact ; la médiathèque repliée partage la hauteur avec les onglets (ligne étoilée, 180 px
  au moins) au lieu d'une hauteur fixe de 380 px.
- **LOG** : trois colonnes proportionnelles (heures 1,3* de 240 à 340 px, lignes 3*, conflits 1,2* de 260 à 460 px, 1,5* jusqu'à 600 px en Wide).
  En Compact les heures deviennent un **rail** de 116 px (heure, état, badge ; horloge, compteur et écart en infobulle) et les conflits passent
  **sous les lignes en bandeau repliable** (en-tête avec le compteur « n à corriger · n à vérifier », ▸ / ▾, 0,7* de la hauteur une fois déplié).
- **GRILLE** : les 168 cases **s'étirent** avec la fenêtre (UniformGrid de 24 rangées, hauteur au moins celle de la vue, défilement en dessous de
  22 px par case) ; légende / copie de journée / exceptions en colonne de droite (0,42* de 300 à 440 px ; deux colonnes de légende en Wide), le
  formulaire d'ajout d'exception derrière « Ajouter ▸ » sous Wide ; en Compact la légende devient un **bandeau de puces** sous les cases (clic =
  pinceau) et copie / exceptions un **volet** par-dessus la grille ouvert par « Exceptions… » ; indices et rappel des gestes masqués.
- **HORLOGES** : **Wide = trois colonnes** (horloges | horloge | vue de l'heure verticale + légende) ; **Regular et Compact = deux colonnes**, la
  vue de l'heure devient un **bandeau horizontal** repliable sous les créneaux (`ClockTimelineControl.Horizontal`, ouvert en Regular, replié en
  Compact, légende des natures en puces dans son en-tête) ; les champs de l'horloge (code, nom, couleur, liste, notes) se replient derrière
  « Champs ▸ » sous Wide (le titre porte déjà code et nom) ; boutons « + » avec le code court (TITRE, FIXE, SÉQ…) sous Wide ; rangée de créneau sur
  **une ligne** (colonnes fixes serrées + source étoilée, ▲ ▼ de rangée écrits en Wide seulement) et sur **deux lignes** en Compact
  (nature · source · libellé / timing · À · jusqu'à · max · durée · de → à) ; les gabarits de recherche d'élément, de source et de boutons sont
  partagés entre les deux dessins.
- **SÉQUENCES / CAMPAGNES / RÈGLES** : colonnes de liste proportionnelles (plus étroites en Compact), pieds en WrapPanel avec statut tronqué,
  blocs de séquence sur deux colonnes en Wide, réservations de campagne étirées comme la grille, surcharges par catégorie en colonnes
  étoilées (catégorie ≤ 420 px), séparations et pénalités côte à côte en Wide.
- **Générer** : aperçu et rapport en colonnes proportionnelles (rapport 1,4* en Compact, 2* en Regular, 2,4* en Wide), lignes d'aperçu en
  colonnes étoilées avec la note d'exception écrite en Wide (infobulle ailleurs), indices masqués en Compact.
- **Tests** (`tests/Radio.Client.Tests/Responsive/`) : `ResponsiveAssertProg` dispose une fenêtre jamais montrée à 1024 × 640, 1280 × 720,
  1366 × 768, 1920 × 1080 et 2560 × 1440 (taille cliente = fenêtre moins le cadre), pose la classe de taille, puis parcourt l'arbre visuel :
  aucun élément visible ne sort de la zone cliente ni de son parent de plus d'un pixel (4 px de jeu pour les liserets), sauf dans le sens où une
  zone défile ; aucun `ScrollViewer` à défilement horizontal désactivé n'a un contenu plus large que sa vue ; les contrôles nommés sont visibles à
  1280 × 720 ; Compact / Regular / Wide changent bien le dessin (rail, bandeau des conflits, « ⋯ », colonnes des horloges). Six onglets × cinq
  tailles × trois skins, plus le dialogue Générer.

### Écarté
- Mesurer la fenêtre elle-même hors écran : `Window.MeasureOverride` suppose un HWND ; le contenu est mesuré par le `ContentPresenter` du gabarit,
  ce qui garde le lien visuel fenêtre → contenu dont les `DataTrigger` ont besoin.
- Une colonne `Auto` pour le rail des heures : une colonne Auto mesure ses listes en largeur infinie et leurs lignes débordent ; le rail est fixe.
- Cacher des colonnes du LOG en Compact : tout reste, en proportion, avec troncature ; le titre garde la plus grande part (3*).
- Un vrai `Expander` pour les bandeaux : pas de style dans le système de design ; un `ToggleButton` + visibilité par trigger suffit.

### Limites connues
- Le bandeau de la vue de l'heure et les champs de l'horloge dépliés en même temps à 1280 × 720 laissent environ 100 px aux créneaux : c'est le
  minimum utile, la fenêtre reste sans chevauchement.
- La classe de taille dépend de la largeur de fenêtre seulement (contrat) : une fenêtre large et basse garde ses colonnes et fait défiler.
- Le panneau Médiathèque hébergé sous le log appartient au groupe C : l'hôte est responsive, son contenu n'est pas vérifié ici.

## Complément du 2026-10-01 — Refonte 2026-10, lot C : horloges « lire avant d'éditer », grille 24 heures

**Origine** : audit UX du poste 0.2.12 ( HORLOGES classée 2e et GRILLE 3e des pages « vraiment
trop bizarres »). HORLOGES : chaque créneau était un formulaire permanent de 6 à 8 contrôles (6 créneaux sur 10 visibles à 1600 × 900, un et
demi à 1280 × 720, « Top hor », « Éléme… », champs horaires de 56 px qui affichaient « 1 » pour 15:00), « + PUB » et « + ÉCRAN » de la même
couleur, « + HOOKS » en anglais et de la teinte du remplissage, Alt+↑/↓ qui contredisait H−1 / H+1 du LOG. GRILLE : 8 heures sur 24 à
1280 × 720, cases « Nuit (gold, sans j… NUIT » mêlant nom d'horloge tronqué et code de séquence, onze commandes en barre, trois verts.
Règles appliquées : T1, T2, T3, T5, T7, T8, T9, T10, T11, T12 (`docs/ux/PRINCIPES.md`).

### Décision — HORLOGES
- **Trois colonnes dans toutes les classes de taille** : horloges | créneaux de l'horloge **en lecture**, vue de l'heure en bandeau dessous |
  **volet d'édition** du créneau choisi. Les colonnes se resserrent (horloges 150 à 300 px, volet 252 à 400 px) ; plus de dessin sur deux
  lignes en Compact ni de vue de l'heure verticale en Wide : une seule mise en page à apprendre.
- **Une ligne de 28 px par créneau, texte entier** : poignée ⋮⋮ · filet de 3 px (couleur de la catégorie, sinon de la nature : celle du
  segment de la vue de l'heure) · numéro · **départ** « 15:00 » · **pastille de nature** (`ClockKindChip`) · **libellé** entier (le libellé
  saisi, sinon ce que fait le créneau : « Remplissage jusqu'à 15:00 », « Écran pub H15 », « Bloc 2 », la catégorie tirée, l'élément fixe)
  suivi de sa **source** en secondaire (« HIT · Succès », « séquence de l'heure · bloc 1 », « PUB15 · cible 1:35 », « 3 titres au plus ») ·
  **heure dite écrite** « fixe 15:00 » / « souple 30:00 » (vide = enchaîné) · durée « ≈ 3:10 » · fin. L'écart ne prend de place que s'il
  existe : pastille « trou 0:45 » / « retard 0:20 » (ambre) ou « déborde 0:20 » (rouge : l'heure fixe coupe ce qui précède) au bout du
  libellé. Au moins 8 créneaux visibles à 1280 × 720 (T9), toute l'horloge STD de démonstration (11 lignes) à 1600 × 900.
- **Volet d'édition** (T8) : « Créneau 3 sur 11 » + pastille, explication de la nature, puis des champs à la largeur de leur contenu :
  Nature, Catégorie, Séquence + Bloc (3 caractères), Élément (recherche de médiathèque dans le volet, Entrée = premier résultat), Écran,
  Libellé, **Départ en trois bascules** Enchaîné · Fixe · Souple (pas d'« Enchaîné » pour un repère), Heure (« 15:00 », champ mono d'au moins
  76 px qui s'élargit avec son texte), Jusqu'à, Au plus (+ unité titres / spots), Prévu (départ → fin, durée, écart). Chaque modification
  recompte l'heure tout de suite ; on enregistre l'horloge entière.
- **Natures** : noms et abrégés du glossaire (`Wording.SlotKindName` / `SlotKindShort` : Titre tiré, Élément fixe, Bloc de séquence, Repère
  horaire, Remplissage, Spots (bloc pub), Extraits à venir, Écran (liste séparée)) et **une couleur par nature, sans doublon** (testé) :
  titre bleu (`Type.Music`), fixe or (`Type.Jingle`), séquence violet (`Mode.Assist`), repère ambre (`Alert`, comme ses traits sur la vue de
  l'heure), remplissage turquoise (`Mode.Live`), spots bleu clair (`Info`), extraits gris (`Type.Bed`), écran rose (`Type.Ad`, comme la bande
  « ÉCRAN PUB H15 » du LOG). Ni vert (action primaire) ni rouge (antenne) ; aucune clé de thème ajoutée.
- **Ajout** par « Ajouter un créneau ▾ » (menu des huit natures : pastille + nom, explication en infobulle, « Inser » écrit sur « Titre
  tiré ») et par « Ajouter après ▸ » du clic droit d'une ligne. Barre de la liste (T5) : Ajouter · Dupliquer (Ctrl+D) · Retirer (Suppr) ·
  ↑ · ↓ (Ctrl+↑ / Ctrl+↓) · « Vue de l'heure ▾ » à droite ; le clic droit d'une ligne reprend ces actions et « Modifier le créneau » (Entrée).
- **En-tête de l'horloge** (`WindowHeader`) : « Horloge STD · Standard musique + habillage », contexte « Liste principale · 10 créneaux ·
  1 repère · 1:00:00 planifié (écart +0:00) · cible 1:00:00 » ; badge d'état toujours écrit : « À L'HEURE » (neutre, le vert est réservé à
  l'action primaire), « MANQUE 1:30 » (ambre), « DÉBORDE 1:40 » (rouge) ; « Propriétés ▸ » déplie code, nom, couleur, liste, notes (ouvert
  d'office pour une nouvelle horloge, par F2 et par un enregistrement refusé faute de code ou de nom) ; « ⋯ » : Dupliquer l'horloge,
  Renommer, Voir dans la grille, Supprimer l'horloge… (plus de bouton rouge permanent). Colonne de gauche : « Horloges » + « Nouvelle », puis
  la liste (filet de couleur, code, écran éventuel en pastille, nom, « 10 créneaux · à l'heure », total planifié en infobulle).
- **Pied** (`WindowFooter`) : statut (badge ambre en erreur) · « non enregistrée » (ambre, seulement s'il y a des changements) · Annuler ·
  **« Enregistrer l'horloge »**, le seul vert, neutre tant que rien n'a changé. Plus de « 5 horloges, 6 catégories » dans le pied.
- **Vue de l'heure** : bandeau de 56 px (84 en Wide), replié d'office en Compact ; chaque segment porte le numéro de son créneau et son
  libellé (« 3 · Ouverture »), texte clair ou sombre au contraste ; les étiquettes de la règle cèdent la place aux drapeaux des repères
  (« H 0:00 ») et à la cible ; fin planifiée en trait plein (plus en vert), cible en pointillé.
- **Temps** (T2) : tout passe par `TimeText` (`ClockPlanner.Time` = `TimeText.Duration`) : départ « 0:00 », « 15:00 », durée « 3:10 », écart
  « +0:12 » / « −40:00 », fin d'heure « 1:00:00 ». `ClockPlanner.Clock` / `Signed` (« mm:ss ») restent pour le LOG et le convertisseur
  `MsToClock`, que leurs lots migrent.
- **Touches** : **Ctrl+↑ / Ctrl+↓** déplacent le créneau (le sens de Ctrl+↑/↓ dans tout le poste ; Alt+↑/↓ reste « heure précédente /
  suivante » du LOG) ; Entrée dans la liste donne le focus au volet, Échap dans le volet revient à la ligne ; Inser, Ctrl+D, Suppr, Ctrl+S,
  F2 inchangés. Ctrl+↑/↓ et Inser restent pris en `PreviewKeyDown` (la liste, un champ ou la fenêtre hôte, qui donne Ctrl+↑/↓ aux lignes du
  LOG, les prendraient sinon). `ShortcutCatalog.Uses` mis à jour : contradiction levée.
- **Confirmations** (T7) : changer d'horloge avec des modifications → « Abandonner les modifications de l'horloge STD ? » (Abandonner les
  modifications, rouge / Continuer l'édition) ; supprimer → « Supprimer l'horloge STD ? » (destructif ; les cases de la grille seront à
  réaffecter) ; enregistrer une horloge vide → « Enregistrer une horloge sans créneau ? » (Enregistrer quand même, vert).

### Décision — GRILLE
- **La semaine à gauche, entière** : 7 jours (« Lundi » … « Dimanche », clic = la colonne) × 24 heures (« 08:00 », clic = la ligne), rangées
  d'une hauteur entière commune (la vue divisée par 24, 17 px au moins) qui grandit avec la fenêtre : **les 24 heures sans défiler à
  1280 × 720** (T9) ; un séparateur de 1 px est dessiné dans chaque case (des rangées fractionnaires d'une `UniformGrid`, arrondies chacune de
  leur côté, se chevauchaient d'un pixel et le masquaient). Chaque case écrit le **code** de son
  horloge sur sa couleur (comme le planning mAirList), texte clair ou sombre au contraste ; la séquence n'est écrite, en petit, que dans les
  cases où elle **diffère de celle que l'horloge reçoit d'habitude** sur la couche affichée (« sans séq. » quand elle manque) ; nom, séquence
  et résumé de l'horloge en infobulle. Case héritée de « toutes les semaines » à 50 %, sélection = cadre de focus, case modifiée = cadre
  ambre, case courante = liseret pointillé.
- **Tous les outils regroupés à droite** (colonne de 270 à 460 px, qui défile si la fenêtre est basse), dans l'ordre du geste :
  **Affichage** (Liste — seulement s'il y a plusieurs listes —, Semaines, « 168 cases sur 168 affectées · 0 avec séquence ») ·
  **Horloge à poser** : palette des horloges **de la liste affichée** (l'horloge d'écran PUB15 n'apparaît plus sur la liste principale),
  pastille code + couleur, nom, nombre de cases, le pinceau encadré ; clic = pinceau (et affectation des cases sélectionnées) ; puis Séquence,
  **Affecter** (Entrée) · **Pinceau** (Ctrl+B ; bandeau ambre « PINCEAU : STD + JOURNEE · … ») · **Effacer** (Suppr) · **Copier une
  journée** (Lundi sur Mardi, toutes rotations) · **Exceptions de date (n)** (« ven. 25/12 · toute la journée » ou « 09:00 », ce qui passe à
  la place, note ; « Ajouter ▸ » déplie le formulaire ; « Supprimer… » confirme) · **pied** : statut, sélection, cases modifiées, Annuler,
  **« Enregistrer la grille »**, le seul vert. Le reste est au clic droit d'une case : séquence seule, copier / coller la journée, tout
  sélectionner, désélectionner, « Modifier l'horloge STD… ».
- **États vides** (T10) : grille sans case affectée sur la couche → « Aucune heure n'a d'horloge pour ces semaines » + le geste ; liste sans
  horloge → « Aucune horloge pour cette liste » + « Ouvrir l'onglet Horloges » ; aucune exception → une phrase qui dit ce qu'est une exception.
- **Échap** arrête d'abord le pinceau, puis désélectionne. Confirmations nommées : « Abandonner les cases modifiées ? » (changement de liste),
  « Supprimer l'exception du ven. 25/12 (toute la journée) ? ».

### Écarté
- Une ligne de créneau dépliée en place plutôt qu'un volet : elle repousse les lignes suivantes et cache la lecture de l'heure pendant
  l'édition ; le volet garde les 8 créneaux et la vue de l'heure à l'écran.
- Garder un bouton « + » par nature : huit boutons colorés (deux rangées à 1280 px) pour un geste rare ; le menu écrit le nom entier.
- Une vue de l'heure verticale en troisième colonne (Wide) : la colonne revient au volet d'édition ; le bandeau horizontal est le même
  dans toutes les classes.
- Ajouter des couleurs de nature aux thèmes : les trois thèmes ont assez de teintes distinctes, et les ajouter aurait touché des fichiers
  partagés.
- Une barre d'outils au-dessus de la grille : elle coûtait la hauteur qui manquait aux 24 heures ; la colonne de droite existait déjà.

### Limites connues
- `WindowHeader` / `WindowFooter` sont des `UserControl` à portée de noms propre : leur contenu ne peut pas porter `x:Name` (erreur MC3093).
  Les actions et le badge de l'horloge sont donc posés à côté du `WindowHeader`, et les boutons « Enregistrer » sont nommés `SaveButton`
  par le code-behind.
- Les listes d'horloges et de créneaux n'utilisent plus de panneau virtualisé : le `VirtualizingStackPanel` garde la largeur de la plus
  large ligne déjà vue, et après un rétrécissement de la fenêtre les lignes débordaient de la liste ; ces listes sont courtes.
- À 1280 × 720, tant que la fenêtre Programmation garde l'en-tête et la barre du LOG sur tous les onglets (cadre du lot B), il reste huit
  créneaux et demi visibles et la colonne d'outils de la grille défile sous « Effacer » ; le cadre allégé rend cette hauteur.
- Une position dans l'heure s'écrit comme une durée (`TimeText.Duration`) : la fin d'heure s'écrit « 1:00:00 », pas « 60:00 » comme dans
  mAirList ; un format « minute de l'heure » relève du socle.

## Complément du 2026-10-01 — Refonte 2026-10, lot B : la fenêtre Programmation devient un cadre (LOG, Régénérer, SÉQUENCES, RÈGLES, CAMPAGNES)

**Origine** : retour de l'exploitant (« certaines pages sont vraiment trop bizarres, il faut les adapter à la logique du truc ») et audit
Audit UX du poste, rang 1 : le cadre commun. La fenêtre était le LOG avec cinq éditeurs glissés dessous : l'en-tête
et la barre du bas du LOG restaient sur les cinq autres onglets, où ils agissaient sur une heure invisible ; chaque onglet empilait sa barre
« Annuler / ENREGISTRER … » au-dessus ; trois verts (GÉNÉRER LA JOURNÉE, AFFECTER, ENREGISTRER) ; les touches Ctrl+T, Ctrl+G, Ctrl+E, R du
LOG contredisaient leur sens à l'antenne. Ce complément couvre les fichiers du lot B ; GRILLE et HORLOGES (lot C) sont hébergés tels quels.

### Décision
- **Un cadre, six onglets dans l'ordre du métier** : LOG · GRILLE · HORLOGES · SÉQUENCES · RÈGLES · CAMPAGNES (`ProgrammingTab`,
  `ProgrammingTabs.Name` / `FromArguments`). Les onglets se désignent par leur nom ; l'index codé en dur qui reléguait HORLOGES en dernier
  (décision d'origine de cet ADR) disparaît. Arguments de lancement : `--log-editor`, `--grid`, `--clocks` (nouveau), `--sequences`, `--rules`,
  `--campaigns`. La barre d'onglets est en haut avec le nom de la station à droite ; **chaque onglet porte son en-tête (`WindowHeader`), son
  corps et son pied (`WindowFooter`)** : plus aucune barre commune, jamais deux barres empilées, jamais deux « Enregistrer », au plus un vert
  (vérifié par `Each_tab_carries_only_its_own_actions_and_at_most_one_green`).
- **Fermeture** : plus de bouton Fermer ; la croix et **Échap** ferment (la limite « Échap ne ferme pas » ci-dessus est levée) avec une
  confirmation qui nomme ce qui serait perdu (« Fermer la programmation sans enregistrer ? — Non enregistré : la grille, les règles. »,
  verbe « Fermer sans enregistrer », choix sûr « Continuer l'édition ») ; les règles non enregistrées comptent désormais. Échap dans la
  médiathèque hébergée efface la recherche puis replie le volet, jamais la fenêtre.
- **LOG** : en-tête = la journée (titre), son résumé (contexte), navigation (◀ Aujourd'hui ▶, Actualiser) et **Régénérer…** ; corps = rail
  des heures | **journée groupée par heure** | conflits ; pied = statut + Médiathèque. Toutes les touches du LOG vivent dans l'onglet LOG
  (le focus y entre à l'ouverture de l'onglet) : une touche ne fait jamais rien sur un onglet invisible.
  - *Rail* : heure, écart, état écrit au féminin (NON GÉNÉRÉE, PLANIFIÉE, CHARGÉE, INTÉGRÉE — c'est l'heure), pastille de conflits ; nom
    d'horloge seulement quand il change ; écart en ambre hors tolérance **−5 s / +10 s** (`LogHourViewModel.ShortToleranceMs` /
    `LongToleranceMs`), gras quand il manque du temps ; ▲ ▼ et « Maintenant » en tête du rail ; clic droit = actions de l'heure.
  - *Journée* : `DayEntries` (toutes les lignes, mêmes instances que `Entries`) groupées par heure dans une `ListCollectionView`
    (`LogEditorWindow.DayView`, groupes triés par heure pour qu'une heure vide qui reçoit ses premières lignes reste à sa place) ; **une heure
    = un bloc repliable** comme les blocs horaires de mAirList, l'heure choisie dépliée ; un clic sur un en-tête déplie et choisit l'heure, une
    ligne d'un autre bloc choisit son heure ; une opération remplace les lignes de l'heure en place (les nouvelles entrent avant que les
    anciennes sortent : le bloc garde sa place et le défilement). Colonnes de la playlist : Heure · Type (pastille `TypeChip`) · Titre ·
    Artiste · Durée · **Fin** · Catégorie ; la colonne Note (vide neuf fois sur dix) devient « assoupli » sur le titre, détail en infobulle ;
    lignes passées grisées.
  - *Actions de ligne* dans la barre de la liste (Remplacer R, Retirer… Suppr, ▲ ▼, « ⋯ ») et au clic droit ; Importer / Exporter /
    Régénérer l'heure dans « ⋯ » et au clic droit du rail (T5).
  - *Conflits* : une ligne par conflit (gravité, libellé, #position), le détail (phrase, conseil) du conflit choisi dessous ; « ? » ouvre
    l'aide **sur la nature du conflit affiché** (`ConflictHelpWindow(kind, severity)`, entrée encadrée et amenée à l'écran).
  - *Plus de « GÉNÉRER LA JOURNÉE » vert* : la génération automatique du serveur prépare les jours à venir ; une journée vide affiche un
    `EmptyState` (« Aucune heure générée pour ce jour… ») avec « Générer la journée » ; régénérer des heures planifiées demande une
    confirmation qui compte et nomme (« Régénérer les heures planifiées du lundi 21 septembre 2026 ? », verbe « Régénérer 12 heures »).
- **Gravités jamais rouges** (règle T3) : à corriger = ambre plein, à vérifier = contour ambre, info = neutre, partout (rail, en-têtes de bloc,
  conflits, rapport, aide) via `Prog.Conflict.Pill` / `Prog.Hour.Badge` (`Themes/ProgResponsive.xaml`). L'infobulle d'un conflit ne montre
  plus « Nature : MarkerGap · gravité : Error » : le détail technique seul (T1).
- **Touches remises d'équerre** (T6, `ShortcutCatalog.Uses`) : Aujourd'hui Ctrl+T → **Alt+Origine** ; Exporter XML Ctrl+E → **Ctrl+Maj+E** ;
  Régénérer l'heure Ctrl+G → retiré (menu « ⋯ » et clic droit) ; Ctrl+Maj+G (générer la journée sans aperçu) → **Régénérer…** (dialogue à
  aperçu obligatoire) ; Ctrl+Alt+G retiré (doublon) ; R gardé mais seulement dans la liste des lignes et écrit sur le bouton Remplacer ;
  Ctrl+↑ / ↓ et Suppr posés sur la liste (la liste consommait Ctrl+↑ / ↓ avant qu'ils n'atteignent la fenêtre) ; Échap ferme la fenêtre.
  Nouvelles portées SÉQUENCES / RÈGLES / CAMPAGNES (Ctrl+S, Ctrl+↑ / ↓, Suppr).
- **Régénérer** (ex-« Générer… », § 10) : période + plage horaire en listes d'heures (« 06:00 », plus de « 0 » / « 23 » nus),
  « Écraser les heures planifiées » **décoché par défaut**, numéro de tirage sous « Avancé » ; aperçu calculé à l'ouverture et **groupé par
  effet** (`PreviewGroups` : à générer, à régénérer, conservées, déjà dans la playlist : intouchables — gris, replié ; plus de « VERROUILLÉE »
  rouge) ; heure seule pour une période d'un jour ; le seul vert dit son effet (`RunText` : « Régénérer 13 heures », « Rien à générer » neutre) ;
  rapport à droite seulement après l'écriture.
- **SÉQUENCES** (§ 6) : une colonne étroite par bloc, catégories empilées (code jamais collé au nom), glisser-déposer dans un bloc ou vers un
  autre (`MoveSlotTo`), Ctrl+↑ / ↓, Suppr et clic droit ; contexte « Utilisée par STD (blocs 1 et 2) · 112 cases de la grille » (horloges des
  cases et exceptions qui l'affectent, blocs que ces horloges jouent : créneaux « Bloc de séquence » et remplissages sans source propre) ;
  « aucune horloge ne joue ce bloc » en ambre sous un bloc orphelin ; « 3 séquences · 6 catégories » au lieu de « 3 séquence(s) ».
- **RÈGLES** (§ 8) : « Séparations » (même artiste, même titre, même fichier — ex-« piste » —, même album, « min » écrit à côté), « Tirage »
  (%, s, « sur 10 »), « Assouplissement » avec les préréglages **Strict (écart accepté 0) · Équilibré (40) · Souple (100)** qui remettent les
  coûts par défaut sans toucher aux séparations (`RulesPreset`, « Réglage actuel : personnalisé » sinon), valeurs détaillées repliées ; plus de
  « valeurs de la station pilote », d'« ADR-0027 » ni de « comme mAirList sur la station pilote » ; surcharges par catégorie avec **la valeur de la station en gris dans
  chaque champ vide** (T10) ; en Wide, les surcharges à droite des réglages de la station.
- **CAMPAGNES** (§ 7) : formulaire sur deux lignes fixes ; grille jour × heure avec **une colonne par écran** (les listes séparées, plus toute
  liste où la campagne réserve, plus l'écran courant) ; chaque case écrit « +n » quand d'autres campagnes actives de la même période
  occupent l'écran et prend un contour ambre quand le remplissage dépasse la durée cible de l'écran (infobulle « 3 spots · 0:55 sur 0:45 ») ;
  ouverture sur la première réservation (`FirstBookedHour`) ; clic = réserver / libérer, Maj+clic = un passage de plus, clic droit = menu ;
  « Libérer cet écran » devient « Effacer ses passages » (réversible par Annuler tant que rien n'est enregistré) ; « as-run » → « historique
  de diffusion ».
- **Confirmations** (T7) : tous les appels de ces ViewModels passent par `Confirm(question, détail, verbe, gravité, choix sûr)` ; un élément
  se nomme par `TimeText.ItemQuoted` (« Retirer « Jingle » de l'heure 10:00 ? », jamais « « – Jingle » »). **Temps** (T2) : `TimeText` partout
  (« 3:14 », « +1:20 », « 13:21:00 », « lun. 21/09 04:00 »), plus de `ClockPlanner.Clock` ni de `ToString("HH:mm")` dans ces fichiers.
- **Noms dans les en-têtes et pieds** : un `x:Name` est refusé par le compilateur dans le contenu d'un `WindowHeader`, `WindowFooter` ou
  `EmptyState` (MC3093 : ces UserControls ont leur propre portée de noms, contrairement à ce que dit leur documentation) ;
  `Controls/ProgName` (`c:ProgName.As="SaveButton"`) pose le nom à l'exécution et `ProgName.Register` l'inscrit dans la portée de la fenêtre
  pour `FindName`.

### Écarté
- **Garder une barre commune « Fermer »** sous les onglets : elle s'empilait avec le pied de chaque onglet (T4) ; la croix et Échap suffisent.
- **Supprimer le rail des heures** au profit des seuls blocs : le rail donne les 24 heures d'un coup d'œil (« à corriger », écart) quand les
  blocs n'en montrent qu'une poignée ; les deux se répondent (l'heure choisie est en évidence des deux côtés).
- **Médiathèque en volet latéral** (audit § 4) : `MediaBrowserPanel` (lot D) se dessine selon la classe de taille de la *fenêtre*, pas selon
  sa propre largeur ; dans un volet de 560 px il déborderait. Elle reste sous la journée, au-dessus du pied (qui ne se retrouve plus au
  milieu) ; demande faite au lot D.
- **Durée estimée par bloc de séquence** (audit § 6) : une catégorie ne porte pas de durée moyenne côté poste, et la durée d'un bloc dépend
  de l'horloge qui le joue (remplissage jusqu'à un repère) ; afficher « ≈ 14 min » serait inventé. Remplacé par « joué par STD ».
- **Un dialogue à plusieurs choix pour « Régénérer la journée »** : la confirmation à verbe compte les heures, le dialogue « Régénérer… »
  sert pour choisir.

### Limites connues
- Le poste ne connaît ni l'heure ni l'horizon de la génération automatique (réglages serveur, sans API) : le LOG écrit « la génération
  automatique du serveur prépare chaque nuit les jours à venir », pas « généré jusqu'au 15/10 · prochaine passe à 03:30 ».
- La gravité d'un conflit vient du serveur : un « Heure trop longue » envoyé en INFO reste neutre même si sa phrase annonce une coupe.
- La catégorie d'une ligne du LOG est le libellé de source du serveur (« PUB · Garage du centre », « DECRO… ») : tronquée avec infobulle.
- Le glisser-déposer des catégories se fait à la souris ; au clavier, Ctrl+↑ / ↓ ne déplacent que dans le bloc (passer d'un bloc à l'autre :
  retirer puis ajouter).

## Complément du 2026-11-12 — Créneau « Condition » dans l'éditeur d'horloges (contrat 1.30)

Contexte : un créneau dont le contenu dépend du jour et de l'heure, à la minute (« s'il est de telle heure à telle heure je fais ça, sinon
telle heure je fais ça, sinon rien »). Le modèle, la règle du jugement et la génération sont côté serveur (complément ADR-0011 du
2026-11-11 côté serveur) ; le code de la règle est dans le contrat (`ClockConditions`), recopié tel quel ici.

### Décision
- **Une seule règle, celle du contrat.** `ClockPlanner.Judge` appelle `ClockConditions.JudgedOffsetsMs` puis `Match` ; `Compute` remplace
  chaque Condition par `ClockConditions.Effective` avant de compter. Le compteur de temps et l'aperçu retiennent donc le même cas que le
  générateur (prouvé sur les vecteurs de `LogGeneratorConditionTests` et sur les 168 heures contre `ClockConditions.Resolve`). Le jugement
  se fait **à la position prévue du créneau** (heure fixe ou souple, sinon repère ou heure dite précédente, sinon fin du remplissage
  précédent, sinon le top), jamais au départ estimé : le tirage ne change jamais le cas. Pour juger un créneau à sa propre minute, on lui
  donne une heure souple (règle validée par l'exploitant).
- **Interface** : la nature « Condition » (teinte `Brush.Mode.Auto`, la seule libre parmi les natures ; aucune clé de thème ajoutée) n'entre
  pas dans `ClockPlanner.Kinds` (l'ancien poste lie et épingle les neuf natures) ; elle passe par `ClockSlotChoices.Kinds` (`KindsFor`), que
  lisent la liste du volet et le menu « Ajouter un créneau » (refait à chaque ouverture, la Condition en dernier après un trait). Le volet
  montre une carte par cas : sept bascules de jours (lundi d'abord), « de [06:30] à [09:15] » en `TextBox.mono` (« 6:30 », « 06h30 »,
  « 0630 » ; saisie appliquée à la sortie du champ ou à Entrée, voir plus bas), « Toute la journée », « jusqu'au lendemain », contenu en segments
  Élément fixe · Titre tiré · Rien, recherche d'élément en ligne (`MediaItemPicker`), monter / descendre / dupliquer / retirer, « Ajouter un
  cas » ; « Sinon » est toujours la dernière carte. Sous chaque cas, `ClockConditions.Hits` : « s'applique à n heures sur 168 », ou la
  puce ambre « jamais atteint à +30:00 ». Ligne de la liste : `ClockConditions.Describe` par cas (deux au plus, puis « + n autres »),
  « sinon : … », puce « jugé à +30:00 » (ambre si un cas n'est jamais atteint ou si le départ estimé changerait de cas). Sous le cadran,
  « Aperçu pour [jour] à [heure] » (maintenant par défaut) pilote le cadran et la durée prévue, et la carte du cas retenu porte « APERÇU ».
- **Avertissement d'écart** : si le départ estimé d'un créneau enchaîné change de cas pour au moins une des 168 heures
  (`ClockPlanner.CaseShifts`), le volet écrit « prévu vers 3:30, jugé à 0:00 : donnez-lui une heure souple ».
- **Compatibilité** : `ILogStore.SupportsConditionSlots` (API : contrat ≥ 30 ; démonstration : vrai). Face à un serveur plus ancien,
  l'entrée est grisée avec `ClockConditions.TooOldServer` (infobulle visible même grisée) et ni l'éditeur ni `ApiLogStore.SaveClockAsync`
  n'envoient une horloge qui contient une Condition (ce serveur perdrait les cas sans le dire). **Relecture après écriture** : si l'horloge
  rendue par le PUT n'a plus les cas (serveur qui annonce 1.30 sans le code, comme la copie de serveur de ce dépôt), le poste le dit,
  garde l'horloge « non enregistrée » telle que faite et reprend l'identifiant rendu (le geste suivant ne crée pas de doublon). Une nature
  inconnue (≥ 10) s'affiche « Créneau d'un type plus récent », en lecture seule, et bloque l'enregistrement.
- **Horloge d'un écran** : une Condition ne se pose que dans l'horloge de la liste principale (un écran passe à sa minute d'insertion, la
  condition y serait jugée au début de l'heure) ; dans l'horloge d'un écran l'entrée est grisée avec `ClockConditions.MainListOnly` et
  l'enregistrement est refusé avec la même phrase que le serveur.
- **Ligne de la liste** : le libellé et la précision sont dans un `DockPanel` (et non plus un `StackPanel` horizontal) ; une précision
  longue s'abrège avec « … » au lieu d'élargir la ligne au-delà de la liste (la durée prévue était coupée).

### Écarté
- Mettre la Condition dans `ClockPlanner.Kinds` : casse l'épingle et la liste de l'ancien poste, qui ne doit plus évoluer.
- Juger au départ estimé du compteur : le cas dépendrait des durées estimées et ne serait plus celui du générateur.
- Un libellé par cas dans le volet : le contrat le porte (`ClockSlotBranchDto.Label`) et le poste le renvoie tel quel, sans le proposer à
  la saisie pour garder la carte compacte.

### Limites connues
- L'aperçu juge une semaine de référence sans changement d'heure ; les nuits de passage été / hiver sont jugées par le serveur à l'instant
  réel (`ClockConditions.LocalAt`).
- La liste des horloges compte chaque Condition avec le cas retenu à l'heure de l'aperçu (elle est recalculée quand l'aperçu change) ; la grille,
  sans aperçu, la compte avec son cas « Sinon ».

### Ajout du même jour — conflits des écrans intégrés (relecture du serveur)
Le serveur écrit le conflit d'une Condition posée dans l'horloge d'un écran (`ClockConditions.MainListOnly`) dans l'heure de l'écran, pas
dans l'heure principale qui intègre cet écran : le LOG de la liste principale disait cette heure « rien à corriger ». Désormais, liste
principale affichée, le poste lit les heures des écrans présents dans la journée (une lecture par écran, toutes en même temps) et chaque heure principale compte,
en plus des siens, les conflits à corriger et à vérifier des écrans dont elle porte les copies (rail, résumé de la journée, volet des
conflits, phrase préfixée « Écran « nom » : », sans position). Sans réponse pour un écran, ou si les heures rendues ne sont pas celles de sa liste, chaque heure qui l'intègre porte
un conflit « Écran non lu » (à vérifier) au lieu de se dire propre ; une
opération sur l'heure garde ceux de l'écran tant qu'il y est.

### Ajout du même jour — seconde relecture du poste
- **Heures tapées au clavier** : les champs « de » / « à » d'un cas, l'heure dite et la borne « jusqu'à » d'un créneau s'appliquent à la
  sortie du champ ou à Entrée (liaison `Explicit`, `ClocksPage.Commit`), jamais à chaque frappe : « 25:00 » tapé lettre à lettre laissait
  02:00, « 18 h 30 » laissait 18:00, « 7:3 » laissait 07:00, sans rien dire. Une saisie illisible, vide ou hors bornes laisse la valeur
  d'avant, le champ la reprend (la liaison ne republie pas une valeur inchangée : `Commit` relit la propriété) et une phrase sous le cas ou
  le créneau dit pourquoi ; les espaces sont permis (« 18 h 30 »). L'heure dite n'est plus ramenée en silence à 24:00:00.
- « Cochez au moins un jour » et « La fin doit différer du début » s'affichent sous le cas pendant la saisie ; boutons et champs des cas
  portent un nom lu par le lecteur d'écran (« Monter le cas 2 », « Début du cas 2 ») ; Échap ferme la recherche d'élément d'un cas.
- La relecture après écriture compare le contenu des cas (jours, plage, nature, élément, source, libellé), pas seulement leur nombre.
- **Saisie en cours** (troisième passe) : tant qu'un champ à saisie appliquée contient un texte différent du modèle, l'éditeur le sait
  (`HasPendingInput`, posé par la vue à chaque frappe). Enregistrer (Ctrl+S, bouton) applique d'abord la saisie (`PendingInputCommitter`) ;
  refusée, rien n'est enregistré et la raison est dite. Changer de créneau (même par le code ou le cadran), d'horloge, créer ou dupliquer
  l'applique aussi d'abord, au créneau qu'elle visait. L'onglet compte comme modifié : une relecture venue de la synchronisation attend
  l'enregistrement ou l'abandon au lieu d'effacer la saisie. Annuler abandonne la saisie avec le reste. « Au plus », « bloc » et la durée
  d'un voice track suivent la même règle (durée hors bornes : ramenée et dite) ; les messages de saisie s'effacent quand on quitte le créneau
  ou qu'on annule ; une heure dite au-delà de la cible le dit dès la sortie du champ (l'enregistrement la refuse toujours).
- **Quatrième passe** : une saisie en attente compte aussi pour la fermeture du poste (`HasUnsavedChanges`, nom de l'horloge dans la
  confirmation) et pour le point de l'onglet ; à la fermeture, elle s'applique d'abord (refusée : le poste reste ouvert sur la Programmation
  et dit pourquoi). **Échap** dans un champ qui contient une saisie l'abandonne (le champ reprend la valeur d'avant, l'horloge ne change pas) ;
  un second Échap revient à la liste. Un refus va aussi dans la ligne d'état, qu'une relecture différée ne fait plus taire. Une saisie qui
  reformule la même valeur (« 7:00 » pour 07:00) n'est pas en attente : la valeur interprétée est comparée, pas le texte.

### Complément du 2026-11-14 — choix d'un élément dans un cas de Condition
- **Défaut** : dans la recherche d'élément d'un cas « Élément fixe », le clic sur un résultat ne prenait rien. Le bouton de chaque ligne
  cherchait sa commande sur le contexte de la liste en le lisant comme un `MediaItemPicker`, alors que ce contexte est le cas
  (`ClockBranchViewModel`) : la liaison compilée tombait sur sa valeur de repli (aucune commande), le clic ne faisait que sélectionner la
  ligne (fond à peine plus clair, perdu au retour sur la page) et l'enregistrement redemandait l'élément. La saisie différée des heures
  (`HasPendingInput`) n'y était pour rien. La commande se lit désormais par `((ClockBranchViewModel)DataContext).Picker.PickCommand`.
- **Clavier**, pour le créneau fixe comme pour un cas (la ligne d'état promettait « Entrée ou clic = prendre » sans que rien ne le fasse) :
  ↓ dans le champ descend sur le premier résultat, les flèches parcourent ensuite la liste, **Entrée** prend le résultat actif (à défaut le
  premier) ; une recherche tapée pas encore revenue ne prend rien. La recherche refermée, le focus revient au bouton « Choisir… ». La
  coquille laisse Entrée à une liste de classe `keepsenter` (sinon Entrée sur une ligne de résultat donnait le focus au volet).
- **Résultat actif visible** : la ligne active porte un filet de 3 px à gauche en `Brush.Cue` (au moins 3:1 sur le fond de la liste, WCAG
  1.4.11) ; le fond de sélection seul faisait 1,2:1.

## Complément du 2026-11-17 — Composer une heure depuis la médiathèque dans le LOG

**Constat** : dans Programmation › LOG, ajouter un titre passait par le volet Médiathèque (choisir, puis « Après la ligne ») ou par l'écran
Médiathèque. Pour composer une heure, c'était lent : un aller-retour par titre, pas de glisser vers une place précise.

**Décision, côté poste seulement (le contrat ne change pas : on réutilise `InsertEntryAsync` et la recherche de la médiathèque)** :

- **Fenêtre « Ajouter des éléments »** (Inser, bouton « Ajouter… » de la barre de la ligne) : calquée sur « Ajouter un élément… » de
  l'Antenne. Recherche, pastilles de nature, et l'**arbre des catégories rangées par dossier** (fusionnée
  pendant ce travail : le même sélecteur que dans SÉQUENCES et HORLOGES, sous un bouton « Toute la médiathèque » ▾, « × » pour revenir à tout). Elle se pose **à
  la place du volet de droite, sans voile** (colonne élargie à 420 px, 340 px en 1280) : la liste du jour reste utilisable, on peut y cliquer
  une autre ligne pendant que la fenêtre est ouverte. Elle **reste ouverte** après une insertion : la ligne insérée devient la ligne choisie,
  l'insertion suivante se pose après elle, l'heure se compose dans l'ordre. Sous le titre, « Heure 19:00 · après « Artiste — Titre » » suit la
  ligne choisie, ou dit pourquoi rien ne peut entrer.
- **Clavier complet** : la frappe reste au champ, ↑ ↓ changent le résultat actif, Entrée l'insère après la ligne
  choisie, Maj+Entrée en fin d'heure, Échap ferme et rend le clavier à la liste du jour. Le clavier dans la liste du jour, ses touches
  (R, Suppr, Ctrl+↑ ↓, Alt+↑ ↓) restent les siennes : la fenêtre n'est pas modale. La commande d'une pastille est lue sur le contexte de la
  fenêtre ; le résultat actif porte le filet de 3 px `Brush.Cue`.
- **Glisser-déposer** : depuis la fenêtre (Ctrl ou Maj + clic pour en choisir plusieurs) ou depuis le volet Médiathèque, passé en sélection
  multiple. Un vrai glisser-déposer au format des lignes de la médiathèque (`MediaRowsFormat`, `MediaRowsDragSource`) ; attraper une ligne
  d'une sélection multiple garde la sélection. La liste du jour est la cible : moitié haute d'une ligne = avant, moitié basse = après ; en-tête
  d'écran = avant l'écran ; en-tête d'une heure dépliée = en début d'heure, repliée = en fin. Plusieurs titres **gardent leur ordre**, chacun
  juste après le précédent. Un trait `Brush.Cue` montre la place.
- **Jamais au milieu d'un écran pub** (`LogEditorViewModel.PlaceIn`) : un titre déposé entre deux lignes d'un écran va au bord le plus proche
  (avant l'écran à égalité), et la phrase d'état le dit (« placé avant l'écran « Écran pub H15 », pour ne pas le couper ») ; « après la
  ligne » d'une ligne d'écran choisie se pose après tout l'écran. La règle des écrans elle-même reste celle du serveur :
  le poste évite seulement de couper un écran par ses propres insertions.
- **Refus dits** (`MediaInsertRefusal`) : heure non générée, **heure passée**, **heure chargée** dans la playlist (elle se modifie à
  l'antenne), **autre heure** que l'heure choisie (« cliquez d'abord dans l'heure 20:00 » : un dépôt n'entre que dans l'heure sur laquelle on
  travaille, pour ne pas poser un titre dans un bloc voisin déplié par mégarde), modification en cours. Pendant le survol, la raison
  s'écrit sur la ligne visée (« Dépôt refusé : … », jamais une couleur seule) ; au lâcher, dans la ligne d'état du LOG. Un refus du serveur
  au milieu d'un lot garde ce qui est entré et dit combien.

**Écarté** : une fenêtre modale par-dessus le LOG (comme à l'Antenne) — on ne pourrait pas glisser vers la liste du jour ; une fenêtre qui
se referme après chaque insertion — composer une heure demande plusieurs titres ; accepter un dépôt dans n'importe quelle heure dépliée —
une heure voisine ouverte par mégarde recevrait le titre ; couper un écran puis laisser le serveur le recoller.

**Code** : nouveaux fichiers `LogEditorViewModel.MediaInsert.cs`, `LogPageViewModel.AddMedia.cs`, `LogAddPickerViewModel.cs`,
`ProgrammingScreenViewModel.LogAdd.cs`, `LogAddPickerView`, `MediaRowsDragSource`, `LogPage.AddMedia.cs` ; les fichiers communs (LOG, volet)
ne reçoivent que les points d'accroche. Tests : `LogAddMediaTests` (gestes réels headless : Inser, ↓ puis Entrée, Maj+Entrée, Échap, clic
sur une pastille, arbre des catégories (↓ puis Entrée), Ctrl+clic puis glisser depuis la fenêtre, glisser depuis le volet, dépôt dans l'ordre, au bord d'un écran,
refus autre heure / passée / chargée ; captures 1280 × 720 et 1600 × 900).
