# ADR-0022 — Refonte UI : système de design, fenêtre d'antenne en trois bandes, squelette commun

[English](0022-refonte-ui.md) · **Français**

> [!NOTE]
> Décision écrite pour le premier poste studio, remplacé depuis par le poste Avalonia (`src/Client/Radio.Client.Desktop`). Les choix d'ergonomie valent toujours ;
> les fichiers, contrôles et classes cités ici peuvent avoir changé de nom ou disparu.

**Date** : 2026-09-21 · **Statut** : accepté

## Décision
- **Un système de design en cinq dictionnaires** chargés dans cet ordre : skin (`Colors.xaml` ou `Skins/*.xaml`, index 0 remplacé à chaud par `SkinManager`), `Tokens.xaml` (grille 8 px, tailles, rayons, durées, opacités), `Typography.xaml` (quatre niveaux : affichage ≥ 96 px, titre, courant 22 px, secondaire 16 px), `Icons.xaml` (un jeu vectoriel 24 × 24), `Controls.xaml` (un style implicite pour **chaque** contrôle utilisé). Direction visuelle écrite dans `docs/ux/PRINCIPES.md` ; `UI-GUIDELINES.md` reste la référence courte par écran.
- **Trois thèmes complets** : Studio Dark (régie), Bureau clair (programmation), Contraste maximal. Chaque skin redéfinit toutes les clés `Brush.*` ; les vues n'utilisent que `DynamicResource`. Contrastes et couverture des styles vérifiés par test statique (`DesignSystemTests` : texte primaire ≥ 7:1, secondaire ≥ 4,5:1, texte sur accent ≥ 4,5:1 ou ≥ 3:1 pour le texte clair gras sur rouge/violet ; pas de couleur en dur ; pas de `MessageBox`).
- **Casse de phrase par défaut**, majuscules réservées aux états, aux modes et aux boutons d'antenne. Deux couleurs de texte sur accent (`Text.OnAccent` sombre pour vert/ambre/bleu, `Text.OnDark` clair pour rouge/violet).
- **Dialogue maison** (`DialogWindow`) pour toute confirmation : bouton rouge et focus initial sur Annuler quand l'action détruit, raccourcis écrits ; `IDialogService` inchangé pour les ViewModels.
- **Galerie** `--gallery` (avec `--skin <nom>`) pour voir et capturer tous les composants ; `tools/ui-shots.ps1` produit les captures des fenêtres dans les trois thèmes.
- **Fenêtre d'antenne en trois bandes** : état en haut (mode, station, alertes pleine largeur seulement quand elles existent, horloge), playlist à gauche et zone contextuelle à droite (deck à l'antenne en grand avec le temps restant en affichage, deck suivant en moyen, deck vide replié sur une ligne, cartwall redimensionnable ; deux decks A et B, comme une régie à deux players), une seule barre d'actions ordonnée en bas (antenne · modes · outils) avec la dernière information du journal.
- **Squelette commun des fenêtres secondaires** : titre + contexte à gauche, action primaire à droite, corps, barre de statut d'une ligne (badge seulement en erreur).

## Écarté
- Une bibliothèque de contrôles tierce (MahApps, ModernWpf) : dépendance lourde, styles à surcharger de toute façon, thème à chaud moins maîtrisé.
- Icônes par police (Segoe Fluent) : dépend de la version de Windows ; les géométries embarquées se rendent partout et se recolorent avec le thème.
- Refaire les ViewModels : ils ne bougent pas (tests inchangés) ; seules les vues et les services de dialogue changent.

## Complément du 2026-09-23 — decks à hauteur fixe (retour : « Faudrait améliorer ce visuel »)
- **Constat sur capture** : la carte à l'antenne était lavée de rouge (onde sans contraste, cinq rouges en concurrence : lettre, badge, fond, contour,
  STOP), la lettre A géante face à un B petit, la carte à l'antenne bien plus haute que la carte prête (la disposition sautait à chaque transition),
  le vumètre illisible (« CRÊTE » minuscule, échelle tassée, barres fines), deux typographies de temps (« 7.9 » ambre géant contre « −03:26 » petit),
  « intro 00:09 » affiché alors que l'intro était passée, la note d'exclusivité en ambre comme une alarme, un en-tête écrasé par le compteur.
- **Décision** : la carte à trois tailles (grand / moyen / replié) de la décision d'origine est abandonnée. **Une seule carte**, même hauteur et même
  structure dans les six états (vide, prêt, à l'antenne, pause, fondu, erreur) : en-tête 90 px (tuile de lettre 40 × 40 dans la couleur d'état, titre
  20 px, artiste, puces ; badge d'état écrit, temps 38 px mono, sous-ligne), onde 60 px pleine largeur, vumètre 40 px, boutons 44 px. L'état se dit par
  **une barre de 6 px** sur le bord gauche, un **badge écrit** et la tuile ; la surface reste neutre (teinte de l'état à 7 %, contour 1 px à 50 %).
  Rouge = à l'antenne, vert = prêt, ambre = pause / fondu, rouge sombre = erreur, gris = vide. Comme les players mAirList ou Zetta : calme, l'état
  porté par une barre et un mot, jamais par un lavis.
- **Temps** : un format, une taille (`FontSize.Deck.Time` 38 px, troisième taille du niveau Affichage) sur les deux decks : « −03:26 » à l'antenne,
  dixièmes seulement sous 10 s (« −7.9 »), ambre sous 10 s, rouge sous 3 s, **fixe** (plus de pulsation) ; durée « 3:31 » en texte secondaire sur le
  deck prêt. Dessous : « fin HH:mm:ss » (heure projetée = heure de l'horloge UI + reste) ou « attend la fin du deck A » en texte atténué.
- **Puces vivantes** sous le titre : INTRO 0:07 (décompte au supérieur, seulement pendant l'intro), OUTRO, SEGUE, FICHIER MANQUANT : une barre de
  couleur + un libellé sur un fond neutre, jamais un fond plein de plus.
- **Vumètre** refait (`LevelMeterControl`) : deux barres de 8 px, segments vert / ambre / rouge (`Brush.Meter.*`), crête tenue 1,5 s puis chute à
  24 dB/s, point de saturation (≥ −0,5 dBFS, 2 s), graduations 0 / −6 / −12 / −24 / −40 dont 0, −12 et −40 écrits ; sans fond, présent (vide) sur
  le deck prêt pour que la colonne garde sa largeur.
- **Onde compacte** : lettres S · O · OUT en haut des traits (cédant la place quand elles se chevaucheraient) ; jamais dessinée sur du rouge.
- **Boutons** : 44 px, largeurs égales, icône + libellé + raccourci écrit (Espace / F10 / F12 : gestes par défaut du catalogue, comme la barre du
  bas) ; STOP en rouge désaturé (`Brush.Deck.StopButton`), PLAY / REPRENDRE en vert seulement quand ils peuvent agir (neutres sinon), PFL violet
  pendant l'écoute (`DeckViewModel.IsPflPlaying`, posé par le ViewModel principal). Commandes et CanExecute inchangés.
- **Mouvement** : seules animations, la chute de la crête du vumètre et un fondu d'opacité de 150 ms à chaque changement d'état ; plus aucun
  clignotement (badge PAUSE, compte à rebours).
- **Skins** : seize clés additives par thème (`Brush.Deck.{OnAir,Ready,Paused,Error,Empty}` et `.Text`, `Brush.Deck.StopButton` et `.Text`,
  `Brush.Meter.{Low,Mid,High,Peak}`), aucune clé existante modifiée ; texte / remplissage ≥ 4,5:1, remplissage / Surface.1 ≥ 3:1, segments /
  Surface.2 ≥ 3:1, vérifiés dans les trois skins (`DesignSystemTests`). Le texte sur un remplissage suit la convention du thème (sombre sur vert /
  ambre / gris, clair sur rouge) plutôt qu'un blanc systématique : le blanc ne tient pas 4,5:1 sur l'ambre ni sur le vert. En Bureau clair le vert et
  l'ambre des decks sont assombris (`#1F8F45`, `#C27400`) pour tenir 3:1 en barre sur le blanc.
- **ViewModel** : tout ce que la carte affiche est calculé dans `DeckViewModel` sans interface (`StateKind`, `StateTone`, `StateBadgeText`, `TimeText`,
  `RemainingText`, `RemainingTone`, `EndTimeText`, `InfoText`, `ShowIntroChip` / `IntroCountdownText`, `ShowOutroChip`, `ShowSegueChip`,
  `PlayHintText`, `IsPflPlaying`, `Now` posé à chaque tic) ; `SizeState`, `CountdownText` et `IsEndingSoon` disparaissent. Tests : `DeckVisualTests`
  (calculs), `PlayerDeckSmokeTests` (six états × trois skins hors écran : aucune exception, même hauteur, même structure, boutons attendus).
- **Écarté** : des hachures pour l'erreur (un pinceau à motif par skin pour un état rare : rouge sombre + FICHIER MANQUANT suffit) ; le gros chiffre
  rouge d'intro (remplacé par la puce INTRO, qui compte à rebours sans faire sauter l'en-tête) ; les raccourcis remappés sur les boutons (la fenêtre
  garde les gestes par défaut, comme la barre du bas ; `MainViewModel.SetDeckHints` est prêt pour la racine de composition) ; un blanc systématique sur
  les remplissages (contraste).

## Complément du 2026-09-24 — fenêtres réactives (retour : « chaque fenêtre doit être responsive »)
- **Constat** : la fenêtre d'antenne était dessinée pour 1920 × 1080 (1900 × 1040 à l'ouverture, minimum 913 × 518), avec des largeurs en pixels
  dans les barres et les colonnes, des `StackPanel` qui débordaient et aucun point de rupture : sur un portable 1366 × 768 ou à 125 – 150 %
  d'échelle, le cartwall passait sous la barre du bas, la barre de navigation passait à la ligne, la playlist coupait ses colonnes ; les
  fenêtres secondaires s'ouvraient plus grandes que l'écran.
- **Décision** : trois classes de largeur partagées par toutes les fenêtres (`Services/Responsive.cs`, propriété attachée héritée
  `Responsive.SizeClass` : Compact < 1280, Regular 1280 – 1799, Wide ≥ 1800, recalculée au `SizeChanged` de la fenêtre par
  `Responsive.Track`), complétées par une classe de hauteur (`HeightClass` : Short < 800, Medium < 1000, Tall) et un booléen `IsDense`
  (Compact ou moins de 1000 px de haut) ; aides `MinSizeClass` / `MaxSizeClass` pour masquer un élément hors de sa plage ; `FitToScreen`
  borne la fenêtre à la zone de travail de son écran au `SourceInitialized` (le framework applique la taille demandée et le centrage **avant** cet
  événement : ce qui est changé là est poussé tel quel à la fenêtre système) puis la recentre. Contrat commun : minimums déclarés (antenne
  1024 × 640, secondaires 800 × 520 sauf besoin moindre), `CanResize`, `Grid` étoile / auto, texte tronqué ou plié, listes verticales,
  `SizeToContent` réservé aux dialogues et à la connexion.
- **Fenêtre d'antenne** : un seul `Grid` pour le corps ; la playlist prend toute la hauteur à gauche, les decks à droite ; le cartwall est
  empilé sous les decks (fenêtre d'au moins 1280 × 800) ou devient un tiroir par-dessus la partie droite de la playlist (bascule CARTWALL et
  STOP CARTS dans la barre du bas, Échap referme, F1–F12 actifs tiroir fermé) : les decks ne sont jamais couverts. Barre de navigation en
  `OverflowPanel` : les outils qui ne tiennent plus passent dans un menu « ⋯ » avec leur raccourci, dans l'ordre. Playlist : colonnes de
  chiffres fixes, « Titre · artiste » calculé sur la place restante (jamais de défilement horizontal), INTRO / CATÉGORIE retirées en Compact,
  artiste sur sa propre colonne en Wide. Bande d'état : puces techniques qui passent à la ligne, puces saines et date masquées en Compact.
  Barre du bas : PLAY NEXT / FADE / STOP gardent 48 px, sous-libellés de raccourci masqués en Compact, modes resserrés, la dernière information
  prend toute la place restante. Decks : carte dense (82 / 36 / 40) dès que la fenêtre est étroite ou basse, structure et commandes inchangées.
- **Fenêtres secondaires** : Paramètres (ouverture à 1280 px, navigation 200 → 150 px, formulaire des comptes sur une colonne en Compact,
  colonne des comptes qui défile sur une fenêtre basse avec une liste de 160 à 320 px, colonnes IDENTIFIANT / NOM AFFICHÉ calculées, STATIONS
  et DERNIÈRE CONNEXION retirées en Compact), connexion (560 px minimum, hauteur au contenu bornée à l'écran, erreur qui plie), aide et aide des
  conflits (listes qui défilent), galerie (`WrapPanel`), dialogue (boutons en `WrapPanel`).
- **Tests** : `ResponsiveAssertMain` (mise en page hors écran, aucun élément visible hors de la zone cliente, aucun contenu rogné par un
  `ScrollViewer` sans défilement horizontal, contrôles clés visibles) et `ResponsiveMainSmokeTests` : cinq tailles × trois skins pour chaque
  fenêtre du groupe, tiroir ouvert et fermé, colonnes par classe, classes de taille et `OverflowPanel` en unitaire.
- **Écarté** : une troisième colonne « cartwall à côté de la playlist » en Wide (à 1920 × 1080 un cartwall pleine hauteur donne des cases de
  120 × 280 px ; utile seulement au-delà de 2300 px) ; des decks côte à côte en Wide (à 1920 le titre à l'antenne perdrait la moitié de sa
  largeur) ; un panneau de mesure pour toutes les barres (les classes suffisent partout, seule la barre de navigation reçoit un
  `OverflowPanel`) ; masquer le sous-titre des en-têtes en Compact (les fenêtres d'aide font naturellement moins de 1280 px : elles y
  perdraient leur contexte) ; une fenêtre d'antenne qui se contente de défiler (l'antenne ne défile jamais).

## Complément du 2026-10-01 — Refonte 2026-10 : socle
- **Constat** (audit du poste 0.2.12, 62 rendus) : la fenêtre Programmation empile les barres de cinq éditeurs ; le vert ne veut plus rien dire
  (trois primaires par fenêtre, primaire désactivé « vert éteint ») ; le code fuit à l'écran (« Music », « WasapiShared », « Ctrl+D1 »,
  « ADR-0027 ») ; cinq formats de temps pour la même chose ; les mêmes touches changent de sens d'une fenêtre à l'autre ; les 30 confirmations
  ont le même dialogue rouge « Confirmer » ; les tests responsives ne voient pas un titre réduit à « . ». La refonte part en **un socle**
  (fichiers partagés, seul, d'abord) puis **cinq lots** parallèles (A antenne, B programmation, C horloges et grille, D médias et outils,
  E poste et exploitation), chacun propriétaire de ses fenêtres. Ce complément décrit le socle ; les règles **T1–T12** sont écrites dans
  `docs/ux/PRINCIPES.md`, désormais **seule source** des règles communes (`UI-GUIDELINES.md` décrit les écrans et y renvoie ; PRINCIPES
  est remis d'accord avec l'ADR-0024 : courant 15 px, boutons 32 px, temps des decks 38 px, et non plus 22 / 48 / 96 px).
- **Boutons** (`Themes/Controls.xaml`) : styles nommés par rôle — `Button.Primary` (un seul vert par fenêtre), `Button.Secondary` (style par
  défaut), `Button.Ghost`, `Button.Destructive` (verbe d'une confirmation destructive ; `Button.Danger` reste comme ancien nom), `Button.Link`
  (nouvelle clé de skin `Brush.Link`, ≥ 4,5:1), `Button.Air` / `.Go` / `.Stop`, `Button.Icon`. **Un bouton plein désactivé devient neutre**
  (fond `Surface.3`, texte primaire, atténué), jamais vert ou rouge éteint. **Le contenu d'un bouton prend la couleur du bouton** : style
  implicite `Text.Inherit` des TextBlock dans `Button.Base` (contenu déclaré) et dans le `ContentPresenter` du gabarit (libellé texte) ; les
  `Foreground="Brush.Text.OnAccent"` posés à la main dans les boutons pleins des fenêtres sont retirés (ou liés à la couleur du bouton pour
  les raccourcis à style local), faute de quoi le neutre désactivé aurait porté un texte sombre sur fond sombre. `Text.Hint` pour un raccourci
  écrit sur un bouton. Casse de phrase par défaut : aucun style ne transforme la casse, les capitales restent réservées aux états, aux modes et
  aux boutons d'antenne.
- **Pastille de type et filet** (`Controls/TypeChip`, `TypeRule`, styles `Chip.Type`, `Rule.Type`) : code de nature écrit sur sa couleur
  (texte clair ou sombre choisi au contraste dans chaque skin), nom en infobulle, filet de 3 px ; **état vide** (`Controls/EmptyState`,
  `Text.Empty`) : ce qui manque, le détail, l'action qui le remplit.
- **Squelette** : `WindowHeader` (titre, contexte, badge d'état, actions de page ; 8 px dessous) et **`WindowFooter`** (statut d'une ligne
  ou badge ambre en erreur ; secondaires · Annuler / Fermer · primaire à droite ; boutons qui passent à la ligne ; « Fermer » à la place
  d'« Annuler » dans les fenêtres non modales ; Échap optionnel pour ne pas voler la touche aux fenêtres qui la traitent déjà).
- **Dialogues** : `IDialogService.Confirm(question, détail, verbe, ConfirmSeverity, choixSûr = "Annuler")` en **membre par défaut** (une
  implémentation qui ne le connaît pas retombe sur l'ancien `Confirm(titre, message)`, gardé pour la migration des 30 appels par les lots) ;
  `DialogWindow(ConfirmRequest)` / `DialogWindow.Ask` : titre = la question, bouton = le verbe, rouge et focus sur le choix sûr seulement si
  destructif (« Entrée » n'est plus écrit sur le bouton rouge puisqu'Entrée va au choix sûr), vert et focus sur le verbe sinon. Aucune API à
  plusieurs choix n'existait : aucune n'est ajoutée.
- **Temps et noms** (`ViewModels/TimeText.cs`, règle T2) : heure du jour « 13:21:00 », durée « 3:14 » / « 1:02:50 », écart « +0:12 » /
  « −1:30 » (vrai signe moins), reste « −3:03 » puis « −7.9 » sous 10 s, compte à rebours d'intro « 0:07 » à la seconde supérieure,
  précision « 3:01.0 » (cue et mix), unités « 2,8 s » / « 120 ms » / « 34 min » / « 1 h 05 min », jour « jeu. 01/10 », et le nom d'un élément
  `ItemLabel` « Artiste — Titre » (le titre seul sans artiste, jamais « – Titre »). `Labels.Clock`, `ShortClock`, `Countdown` et `Type`
  gardent leur API et délèguent : **le format change donc dès le socle** partout où ils servent (« 03:05 » → « 3:05 », « -01:30 » → « −1:30 »,
  « −03:26 » → « −3:26 » sur le deck, pastilles « BED » → « TAPIS », « HOOK » → « EXTR ») ; les tests qui figeaient l'ancien format sont mis à
  jour. Les formats propres à une fenêtre (`ClockPlanner.Clock`, `CueTime`, `MediaBrowserFormat`, formats en ligne) migrent avec leur lot.
- **Vocabulaire** (`docs/ux/vocabulaire.md`, `Services/Wording.cs`) : enchaînement (pas segue), début / fin (pas cue-in / cue-out), extrait
  (pas hook), sonie, tapis, « Spots (bloc pub) » / « Écran (liste séparée) » / « Extraits à venir », numéro de tirage (pas graine), liste (pas
  liste de log), thème (pas skin), WASAPI partagé ; table des termes du code à bannir avec leur remplaçant, cherchés en mot entier.
- **Touches** (`Services/ShortcutCatalog.cs`, règle T6) : affichage en français (« Ctrl+1 », « Espace », « Entrée », « Suppr », « Ctrl+↑ »,
  « Ctrl+Maj+G »), table unique `Meanings` (le sens d'une touche dans tout le poste, lue par l'aide F1 et les Paramètres), inventaire `Uses`
  des touches de chaque fenêtre (tenu à jour : un test le compare aux `KeyBinding` des XAML) et `Contradictions()` (touches qui contredisent
  leur sens : Espace et Ctrl+Entrée en médiathèque, Ctrl+T / Ctrl+G / Ctrl+E / R dans le LOG, Alt+↑/↓ dans les horloges, Ctrl+I / Ctrl+O /
  Ctrl+E / Ctrl+← / S dans le cue, Ctrl+R / R / S dans le voice track, Ctrl+D dans les piges, Ctrl+X à l'antenne), chacune avec le lot qui la
  corrige. **Aucune affectation de touche n'est changée par le socle.** Capture à l'appui : `GestureCapture` (pur, testable) et
  `Controls/GestureBox` (champ que le lot E branche dans Paramètres › Raccourcis ; refuse une lettre seule, les touches du cartwall, Alt+F4).
- **Tests responsives** : `ResponsiveAssertText` (« texte clé non tronqué » : place demandée par le texte comparée à la place visible —
  ellipse, rognage par un parent, champ dont le texte défile — sans compter le sens où une liste défile), avec `TextNotTruncated` /
  `AssertTextNotTruncated` dans les aides des trois groupes ; essayé sur l'antenne à 1280 × 720, il retrouve les « Catégor… » et « Recur… » de
  l'audit et les badges H / S rognés de 2 px.
- **Écarté** : appliquer les nouveaux styles dans les fenêtres des lots (chaque lot le fait dans ses fichiers ; le socle n'a corrigé que les
  couleurs de texte posées à la main que le neutre désactivé rendait illisibles) ; une transformation automatique en capitales des boutons
  d'antenne (un `ContentTemplate` casserait les contenus composés) ; garder l'ancien rendu derrière `Labels` (le format unique ne servirait
  qu'après cinq migrations) ; un dialogue à plusieurs choix (aucun appel n'en a besoin aujourd'hui).

## Complément du 2026-10-01 — Refonte 2026-10 : lot E, poste et exploitation
- **Constat** (rendus `01-connexion*`, `15-piges-*`, `16-parametres-*`, `17-aide-*`) : deux verts pour un seul parcours à la connexion (« Se
  connecter » puis « OUVRIR L'ANTENNE » vert éteint avant même la connexion), mode studio local en case de bas de page, erreur loin du champ,
  « contrat 1.5 » ; Paramètres « du poste » qui mêlent réglages de ce poste et comptes du serveur (deux « ENREGISTRER » verts, « Appliquer »),
  « WasapiShared », raccourcis saisis en texte (« Ctrl+D1 », « Space »), « client.json », console technique d'abord (moniteur avant les règles,
  trois verts) ; piges : rétention et qualité (réglage serveur) en permanence, 12 heures visibles sur 24 à 1280 × 720, heures à venir écrites
  « absente », Ctrl+D qui veut dire « dupliquer » ailleurs ; aide limitée à l'antenne, capsules mal alignées.
- **Connexion** : une colonne, **un seul bouton vert à la fois** — « Se connecter » (Entrée) puis « Ouvrir l'antenne RADIO » (Entrée), l'autre
  n'existe pas ; « Chiffré » / « Non chiffré » écrit sous le serveur (ADR-0039 inchangé) ; une fois connecté, compte et mot de passe se
  replient en « ✓ Connecté : Julie Martin · animateur · Changer de compte » ; l'antenne puis le **mode** en deux cartes écrites
  (« Télécommande : le serveur joue l'antenne ; ce poste la pilote » / « Studio local : ce poste joue l'antenne sur sa carte son ») ;
  **l'erreur s'écrit sous le champ qu'elle concerne** (`ConnectErrorPlace` : serveur — injoignable, certificat refusé, version incompatible ;
  mot de passe — identifiants refusés, mauvais compte en reconnexion ; antenne — aucune station, studio local refusé ; sinon au-dessus de
  l'action) et dit quoi faire (« Serveur injoignable : studio:8080 ne répond pas (…). Vérifiez l'adresse, le réseau ou le pare-feu. », « Ce
  poste (version 0.2.12) n'est pas compatible avec ce serveur. Mettez à jour le poste : Paramètres › Serveur › Vérifier maintenant. ») ; le
  refus d'un certificat garde la phrase de la politique, telle quelle. Pied : « Ce poste : version 0.2.12 · serveur 0.1.0-28 », jamais de
  contrat. « Redémarrer pour mettre à jour » (ADR-0037) passe en secondaire : le vert reste l'antenne. Noms gardés pour les autres lots
  (`HeadingText`, `ConnectActions`, champs nommés « Adresse du serveur » et « Nom du compte »).
- **Paramètres : deux espaces, un modèle chacun.** Navigation groupée « **Ce poste** » (Serveur, Audio, Fichiers, Voice tracking, Raccourcis,
  Console, Diagnostic = journal + version) et « **La station** » (Comptes, réglés sur le serveur). Chaque section a son en-tête commun
  (`WindowHeader` : titre ; contexte « Ce poste « Studio A » · … » ou « La station · réglée sur le serveur, pour tous les postes : chaque
  action s'applique tout de suite » ; badge court ANTENNE TENUE / LECTURE SEULE / ADMINISTRATEUR ; actions de la section : Compter les
  périphériques, Vider le cache…, Importer / Exporter / Tout remettre par défaut, Ouvrir le dossier, Actualiser F5). **Un seul pied** :
  « statut · Annuler · Enregistrer (Ctrl+S) » sur « Ce poste », « Fermer » seul sur « La station » (jamais deux Enregistrer) ; « Appliquer »
  quitte l'écran. Annuler (et Échap) **ne demande confirmation que si quelque chose serait perdu** (`IsDirty` : brouillon du poste comparé à
  l'ouverture ou au dernier enregistrement, console comprise ; « Abandonner les modifications de ce poste ? », destructif, choix sûr
  « Continuer l'édition ») ; Échap abandonne d'abord la saisie en cours (formulaire de compte, apprentissage de la console). Comptes est listé
  pour tous : sans administrateur, la section dit pourquoi elle est fermée (plus de phrase perdue dans SERVEUR). « Serveur » garde son nom : la
  phrase de refus d'un certificat (Radio.Client.Core) renvoie à « Paramètres › Serveur ». `SettingsSection.About` reste dans l'énumération et
  mène à Diagnostic.
- **Vocabulaire et casse (T1, T12)** : pilote « WASAPI partagé / WASAPI exclusif / ASIO » (`Wording.AudioApiName` ; le fichier garde la valeur
  du code) ; niveaux du journal en phrases (« Normal », « Discret », « Détaillé ») ; libellés en casse de phrase au-dessus du champ, la
  précision dessous (« https://serveur:8443 ; une adresse en http bascule… ») ou l'unité à côté (« ms », « Hz · 0 = aucun », « dBFS »,
  « Mo ») au lieu des étiquettes-notices entre parenthèses ; « Gate » ; plus de « client.json » (« le dossier des réglages de ce poste »).
- **Raccourcis (T6)** : une ligne par commande de l'antenne, **capture à l'appui** (`GestureBox` ; F1–F12 et Maj+F1–F12 refusés), affichage
  en français, groupes de l'aide (Antenne, Modes, Ligne de la playlist, Fenêtres et outils), « par défaut : Ctrl+R · Rétablir » quand le geste
  a changé, **conflit écrit sur la ligne** : doublon (« Même touche que « ON (jouer maintenant) » », bloquant à l'enregistrement comme avant)
  ou sens différent dans le reste du poste d'après `ShortcutCatalog.Meanings` (« Ailleurs dans le poste, Ctrl+S veut dire : Enregistrer… »,
  avertissement). Le geste capturé « Ctrl+1 » vaut le défaut « Ctrl+D1 » : aucune surcharge n'est écrite.
- **Console (T8, ADR-0038)** : **les règles d'abord**. La liaison tient en une ligne (« Liaison · Connectée depuis 15:21:45 · … »,
  Connecter, Déconnecter) et « Réglages et diagnostic ▸ » déplie pilote, adresse, port, découpage, recherche, capture et moniteur en clair
  (déplié d'office tant qu'il n'y a ni pilote ni adresse) ; puis le bandeau d'apprentissage, la barre des règles (secondaires), la **liste en
  lecture** (cellules repliées sur deux lignes plutôt que coupées) et la **fiche de la règle choisie en volet à droite** (sous la liste en
  Compact). Le seul vert est Enregistrer.
- **Comptes (T8)** : liste en lecture, formulaire en ligne dépliée dessous ; « Ajouter » vert tant qu'aucun formulaire n'est ouvert
  (désactivé, donc neutre, pendant la saisie), « Enregistrer le compte » (Entrée) dans le formulaire ; « Supprimer… » secondaire ;
  « Réactiver / Désactiver » en casse de phrase ; suppression par `Confirm(question, détail, verbe, Destructive)`.
- **Piges** : les **24 heures tiennent à 1280 × 720** (case de 56 px en hauteur basse ; un test vérifie chaque case sans défilement) ;
  **rétention et qualité (réglage du serveur) repliées par défaut à toutes les tailles** derrière « Rétention et qualité ▸ », la ligne de
  rétention restant lisible ; **actions près de leur objet** : « Télécharger la journée » sur la journée affichée, « Tout cocher · Décocher ·
  Télécharger (3) » (le seul vert) dans la barre des heures cochées, juste sous les cases, avec « 3 heures cochées · 165,0 Mo » ; « Ouvrir le
  dossier » sur la bande des téléchargements ; **états justes** : « à venir » pour les heures futures de la journée (après l'heure en cours
  d'enregistrement quand le serveur enregistre, sinon après l'heure du poste), « absente » pour une heure passée sans fichier, résumé « 4
  heures enregistrées · 41,6 Mo · 7 absentes · 13 à venir » ; antisèche retirée du sous-titre (contexte « RADIO · l'antenne enregistrée heure
  par heure sur le serveur ») ; pied commun (dernière information ou erreur en badge, Fermer · Échap). **Touches** : Ctrl+D est rendu à
  « dupliquer » ; télécharger les heures cochées = **Ctrl+Maj+S** (« enregistrer sous » : une copie sur ce poste, sens ajouté à `Meanings`),
  la journée = Ctrl+A puis Ctrl+Maj+S (Ctrl+Maj+D supprimé), F1 = aide. Fermer pendant des transferts est une question normale (rien n'est
  perdu : les `.part` reprennent), choix sûr « Continuer les téléchargements ».
- **Aide (F1)** : toutes les touches du poste lues dans `ShortcutCatalog` — l'inventaire de chaque fenêtre (`Uses`), les gestes effectifs de
  l'antenne (remappés : « par défaut : Ctrl+R » en précision) et le sens commun (`Meanings`, groupe « Partout ») — groupées par fenêtre, **la
  fenêtre qui l'ouvre en premier** (`HelpWindow(gestes, ShortcutScope)` : l'antenne par Ctrl+F1, les piges et les Paramètres par F1 ; les
  autres lots peuvent l'ouvrir de même) ; recherche (casse et accents ignorés) et filtre par fenêtre ; capsule de touche à gauche, centrée sur
  la ligne, colonne partagée ; état vide écrit.
- **Galerie** : sous-titre aux espacements de l'ADR-0024 (plus de « grille 8 px »), nuancier sans pastilles de type faites main (les
  `TypeChip` les montrent ; plus de « VOIX »), lien (`Brush.Link`), `Text.Empty`, `TypeChip` à la place d'un badge « MUS » écrit à la main.
- **Écarté** : déplacer rétention et qualité dans Paramètres › La station (le ViewModel des Paramètres est construit par `App.xaml.cs`, hors du
  lot : à faire à la fusion en lui passant le magasin des piges) ; une écoute (PFL) d'une case de pige (il faut un lecteur de pré-écoute dans
  la fenêtre : travail à part) ; un volet latéral pour le formulaire des comptes (la liste à six colonnes ne tiendrait plus à 1280 px) ; des
  `RadioButton` / `Expander` (pas de style implicite dans `Controls.xaml` : cartes `ListBox` et bascules `ToggleButton` à la place).

## Complément du 2026-10-01 — Refonte 2026-10 : lot A, fenêtre d'antenne
- **Constat** (rendus `02-antenne-*`, poste 0.2.12) : la barre du haut mêlait les fenêtres et des actions de ligne grisées faute de sélection
  (« Cue Ctrl+E », « Voice track Ctrl+T », « Mix Ctrl+X ») ; deux rangées de huit boutons au-dessus de la playlist, trois à 1280 × 720 ;
  le titre de la ligne à l'antenne réduit à « . » par les badges ON AIR et INTRO 5 ; « INTRO 5 » dans la liste et « INTRO 0:06 » sur le deck
  au même instant ; deux grands chiffres de 38 px (le reste à l'antenne et la durée du suivant) ; ON, PLAY NEXT et PLAY en vert ; quatre
  puces saines dans la bande d'état et l'alerte « SILENCE 4 s » réduite à une puce ; lignes entièrement teintées par nature (patchwork,
  lignes jouées et sélection mal lisibles) ; cases de cartwall de 280 × 230 px en 2560 × 1440 ; « Cartwall 7,5 ms » à l'animateur ; SOLO en
  violet plein ; colonnes « Catégor… », « Recur… » coupées ; Ctrl+X (« couper » partout sous Windows) pour l'éditeur de mix.
- **Barre du haut = des fenêtres** (T5) : Programmation, Médiathèque, Piges ; Paramètres, thème, aide. Elle ne contient plus rien qui soit
  grisé faute de sélection. Cue, voice track et mix agissent sur une ligne : ils passent dans la rangée d'actions de la playlist et au clic
  droit (le geste de mAirList).
- **Playlist** : en-tête « Playlist » + résumé de l'heure (à venir, fin, HEURE FIXE, ÉCART) + **« Toute la playlist ▾ »** (charger l'heure
  suivante, retirer les joués, vider : les actions sur la liste entière) ; **une seule rangée** d'actions sur la ligne choisie (`LineTools`,
  `OverflowPanel`) : ON · PFL · Jouer ensuite · Retirer, puis Cue · Voice track · Mix · Recycler, ce qui ne tient pas dans « ⋯ » avec son
  raccourci ; tous neutres. Colonnes calculées sur **la largeur réelle de la liste** (et non la classe de taille) : Heure · Type (pastille
  `TypeChip`) · « Titre · artiste » · **État** (colonne fixe : ON AIR, « INTRO 0:07 », MANQUANT) · Durée · Fin, puis Intro et Catégorie
  seulement si le titre garde 220 / 300 px, l'artiste sur sa colonne au-delà de 560 px ; la colonne « Reste » disparaît (le reste est le
  grand chiffre du deck). Lignes neutres (T11) : filet de type de 3 px au bord + pastille, ligne à l'antenne teintée de rouge avec liseret,
  sélection en fond plein avec liseret, lignes passées grisées. La bande de fin d'heure passe à la ligne au lieu d'être coupée. Playlist
  vide : `EmptyState` avec Charger l'heure suivante · Médiathèque · Programmation.
- **Decks** : seul le reste à l'antenne est en 38 px ; la durée du deck prêt ou vide passe en 20 px atténués (le complément du 2026-09-23
  « une seule taille de temps » est révisé) ; PLAY et REPRENDRE neutres (**un seul vert : PLAY NEXT**, T3 ; l'état PRÊT se lit à la barre,
  à la tuile et au badge) ; pastille de type du socle ; « ENCHAÎNEMENT » à la place de « SEGUE » (vocabulaire) ; le nom complet en infobulle.
  Le décompte d'intro de la ligne reprend celui du deck à chaque tic et dès que ses marqueurs arrivent : le même texte au même instant.
- **Bande d'état** : une seule puce **« TECHNIQUE OK »** quand serveur, base, encodeurs et console vont bien (détail d'une ligne par état
  en infobulle, « TECHNIQUE OK · NON CHIFFRÉ » quand la liaison passe en clair : la sécurité reste écrite, ADR-0039) ; sinon **chaque
  panne écrite en ambre** (SERVEUR PERDU, SESSION EXPIRÉE, BASE PERDUE, « Contribution COUPÉ », CONSOLE PERDUE) ; la mise à jour prête
  devient neutre. **Alertes d'antenne en bande pleine largeur** sous la bande d'état (`AlertBand`, ambre, 20 px), rien quand il n'y en a pas.
- **Cartwall** : cases plafonnées à 96 px de haut en Wide et playlist à 2/3 de la largeur (3/5 sinon) : l'espace gagné revient à la
  playlist ; contenu étiré aux coins (raccourci en haut à gauche, durée en bas à droite), textes clairs sur le rouge ON AIR, « MANQUANT »
  comme dans la playlist ; **SOLO | MIX** en deux choix écrits (fond de sélection, plus de violet) ; latence dans l'infobulle, écrite en
  ambre seulement au-delà de 40 ms ; panneau d'édition sans vert (« Appliquer », « Vider la case », « Ajouter une page », « Fondu … ms »).
- **Formats et noms (T2, T7)** : heures, durées, restes, écarts et décomptes de l'antenne passent par `TimeText` (plus aucun format de temps écrit à la main ni par `Labels.Clock` / `Countdown`) ;
  confirmations nommées : « Retirer « Stromae — Alors on danse » de la playlist ? » (titre seul pour un jingle), bouton rouge « Retirer » ;
  « Vider la playlist ? », bouton « Vider la playlist » ; messages au pluriel juste (« 3 éléments joués retirés de la playlist »), élément
  nommé par `TimeText.ItemQuoted` (le message d'insertion d'un voice track garde le titre seul, comme la fenêtre de voice track).
- **Touches (T6)** : l'éditeur de mix passe de Ctrl+X à **Ctrl+Maj+X** (même lettre, « X-fade » ; Ctrl+X reste « couper » dans le sens
  commun), devient **remappable** comme le cue et le voice track (`ShortcutCatalog.All` « MixEditor », Paramètres › Raccourcis) ; plus
  aucune contradiction à l'antenne dans `ShortcutCatalog.Contradictions()`. Touches d'antenne fixes inchangées (Espace, F10, F12, Ctrl+1/2/3,
  F1–F12 et Maj+F1–F12). L'aide s'ouvre sur l'antenne (`HelpWindow(gestes, ShortcutScope.Antenna)`).
- **Tests** : `ResponsiveMainSmokeTests` (colonnes à la largeur de la liste avec le titre gardé, barre du haut = fenêtres, une rangée
  d'actions, douze lignes entières à 1280 × 720, puce technique et bande d'alertes, **textes clés entiers** — titre, temps et sous-ligne
  des decks, puce d'intro, horloge, résumé de l'heure, heures, fins, durées et états de toutes les lignes visibles, bandes d'écran et de fin
  d'heure — à 1280 × 720, 1600 × 900, 1920 × 1080, 2560 × 1440 puis de nouveau 1280 × 720, dans les trois thèmes), `PlayerDeckSmokeTests`,
  `HourEndTests`, `ScreenGroupsTests`, `SessionExpiredBannerSmokeTests` et un nouveau `AntennaRefonteTests` (confirmations, formats,
  décompte d'intro identique, puce technique, SOLO / MIX, Ctrl+Maj+X).
- **Écarté** : garder le cartwall empilé à 1280 × 720 (il resterait 140 px sous les decks pour douze cases : il reste en tiroir sous 800 px de
  haut) ; fusionner l'état et le reste dans une seule colonne (ON AIR et le décompte d'intro se lisent mieux seuls, le reste est sur le deck) ;
  une colonne d'état qui écrirait aussi « joué » (les lignes passées sont grisées) ; REPRENDRE en vert pendant une pause (deux verts à
  l'écran ; le badge PAUSE ambre dit l'urgence) ; supprimer le décalage de la bande d'état (c'est une information d'antenne, pas technique) ;
  une touche sans X pour le mix (Ctrl+J, Ctrl+Maj+M) : Ctrl+Maj+X garde la lettre que les animateurs connaissent ; changer `OverflowPanel` pour
  un « ⋯ » toujours visible (socle) : les actions sur toute la playlist ont leur propre bouton dans l'en-tête.
- **Limite connue** : hors écran, les tests responsives déduisent la classe de taille de la zone cliente (1280 × 720 donne 1264 px, donc
  Compact) ; une fenêtre maximisée de 1280 px est Regular (rendus `UxAuditShots`). Les colonnes ne dépendant que de la largeur de la liste,
  la mise en page vérifiée est la même ; seuls les raccourcis écrits et la puce saine diffèrent.

## Complément du 2026-10-01 — Refonte 2026-10 : lot D, médias et outils
- **Constat** (rendus `10-mediatheque-*`, `11-fiche-*`, `12-cue-*`, `13-mix-*`, `14-voice-track-*`) : médiathèque en anglais (« Music »,
  « IDs », « Beds »), arbre qui répète les pastilles et les filtres, lignes teintées par type, actions loin de leur ligne (Espace et Ctrl+Entrée
  au sens contraire du reste du poste) ; fiche à cinq onglets en capitales, champs étirés sur 1 000 px, « METTRE À LA CORBEILLE » ;
  cue et mix en « 03:05.000 », « −02:22 », CUE-IN / SEGUE / HOOK, Ctrl+I / Ctrl+O / Ctrl+E pris par l'éditeur et des flèches au pas inverse
  du mix ; voice track à compteur « 00:08.0 », états non écrits, R / S / Ctrl+R qui veulent dire autre chose ailleurs, puces « GATE » / « COMP ».
- **Médiathèque** (`MediaBrowserPanel`, `MediaBrowserViewModel`) : en-tête commun « Médiathèque » qui écrit la cible (« Insertion vers :
  playlist ») ; pastilles de type en français dans l'ordre du métier (`Wording.KindPlural` : Tout, Musique, Jingles, Pubs, Infos, Voice tracks,
  Tapis, Flux, Commandes) ; arbre « Filtres rapides / Parcourir » sans doublons (`VisibleNodes`, `IsDuplicateNode`) ni code devant les noms ;
  lignes neutres avec `TypeChip` et filet de 3 px (comme la playlist) ; durées, dates et sonie en `TimeText` / français ; **colonnes
  secondaires retirées selon la place réelle** (`DropOrder`, `ColumnsToDrop`, pile LIFO : elles reviennent dans l'ordre inverse) au lieu de la
  classe de taille ; barre du bas dans l'ordre du pied commun avec « ⋯ » à toutes les tailles et « En suivant · playlist » seul vert ;
  « Fermer » quand la médiathèque est une fenêtre (`CloseHost`). Corbeille par `Confirm(question, détail, « Mettre à la corbeille », Normal)` :
  réversible, donc pas rouge.
- **Fiche** (`MediaDetailWindow`, `MediaDetailViewModel`) : 1 280 px ; ligne de lecture et états écrits dans l'en-tête ; cinq sections dans
  l'ordre du métier (Identité, Antenne, Diffusion, Fichier, Historique ; `MediaDetailSectionItem`) ; champs à la largeur de leur contenu dans
  un `WrapPanel` ; type en liste française (`MediaKindOption`) ; marqueurs **en lecture** (`MediaMarkerLine`) avec « Éditeur de cue… » pour les
  changer (lire avant d'éditer) ; dates au calendrier ; historique daté en entier ; « Mettre à la corbeille… » / « Restaurer » dans « ⋯ » ;
  **confirmation à la fermeture seulement si quelque chose serait perdu** (`IsDirty` par signature des champs, prise au chargement et à
  l'enregistrement).
- **Éditeur de cue** : un seul format `CueTime.Format` = `TimeText.Precise(ms, 2)` (« 2:35.12 », saisie des millièmes acceptée ; un champ
  réécrit au centième ne déplace pas un marqueur posé à la milliseconde) ; reste comme sur un deck ; libellés et messages du glossaire
  (`MarkerRowViewModel.Label` / `Noun`, `CueEditorViewModel.Say` traduit les règles de `CueRules` sans toucher au cœur) ; pied commun
  « Enregistrer et fermer » (Entrée) ; aide F1 (bulle « ? » retirée) ; confirmation nommée de fermeture. Drapeaux de l'onde en minuscules du
  glossaire (`WaveformEditor.Markers`, rendu non compact seulement : les decks gardent leurs étiquettes) et règle en `m:ss`
  (`WaveformSampler.FormatTick`).
- **Éditeur de mix** : poignées, résumé et erreurs dans le glossaire (« Enchaînement », « Fin du précédent », « Fondu de sortie », « Début du
  suivant », « Fondu d'entrée » ; `MixEditorViewModel.Say`), valeurs en `TimeText.Precise` ; « Écouter la transition » neutre et **un seul vert,
  « Appliquer à cette transition »** ; « Enregistrer dans les deux titres… » confirmé ; piste du suivant en neutre (`MixEditorControl` :
  `Brush.Text.Secondary` / `Brush.Border.Strong`, la clé de skin `Brush.Wave.Body.Next` reste pour le voice track).
- **Voice track** : état écrit en badge + phrase (`StateLabel`, `StateHint`) ; pastilles `TypeChip` de A et B ; compteur en `TimeText`
  (« 0:08 », « 7.9 ») et textes secondaires en secondes françaises ; bandeau d'étapes en `Brush.Selection` (le vert reste au bouton
  principal) ; résultat « ◁ Réécouter · ↺ Nouvelle prise · ✓ Valider · Annuler » ; poignée choisie encadrée (`CalageHandle`) et calée par
  `NudgeSelectedCommand` ; puces du micro « Silence / Voix détectée », « Compression −1,8 dB » à la largeur du panneau ; confirmations
  nommées (« Abandonner l'enregistrement en cours ? », choix sûr « Continuer la prise »). Les quatre étapes en direct (DÉPART, PARLER, LANCER,
  STOP) gardent leurs capitales : ce sont des boutons d'antenne (T12).
- **Touches (T6)**, inventaire `ShortcutCatalog.Uses` réécrit pour les cinq fenêtres, plus aucune contradiction dans le lot (test
  `Media_and_tool_windows_follow_the_common_meaning_of_every_key`) :
  médiathèque — Espace ne fait plus rien (PLAY NEXT à l'antenne), pré-écoute **Ctrl+P**, « en fin » **Maj+Entrée** (au lieu de Ctrl+Entrée),
  F1 ; cue — flèches **← 100 ms, Maj 1 s, Ctrl 10 ms** (au lieu de 10 / 100 / 1 000), écoutes **Maj+N / Maj+S / Maj+O** (au lieu de Ctrl+I /
  Ctrl+O / Ctrl+E), F1 ; mix — mêmes flèches (Ctrl+← = 10 ms), **S** pose l'enchaînement à la tête de
  lecture, **Entrée** applique et ferme, F1 ; voice track — **M** ouvre le micro (au lieu de R), **F12** = STOP (au lieu de S), **Retour
  arrière** = nouvelle prise (au lieu de Ctrl+R), **1 / 2** choisissent la poignée et ← → / Maj / Ctrl la calent (au lieu de Maj+← pour la
  voix), F1. Sens communs ajoutés à `Meanings` : S (poser l'enchaînement), Retour arrière (défaire ce qu'on a posé) ; F12 et 1–5
  précisés.
- **Tests** : `ResponsiveToolsSmokeTests` réécrit (colonnes lisibles de 2560 à 800 px puis retour, `ColumnsToDrop`, champs de la fiche à leur
  largeur, dates de l'historique entières, textes du cue et du mix, colonne du micro) ; tests des ViewModels mis au glossaire et aux nouveaux
  formats ; `ShortcutCatalogTests` : les touches de l'audit encore ouvertes ne sont plus que celles du LOG (lot B).
- **Écarté** : une mini-forme d'onde dans la fiche (le `MediaDetailDto` ne porte pas de pics : à faire avec un appel dédié) ; le contexte de la
  journée dans le voice track (« 16:12 · heure 16:00 · VT 2 sur 5 ») et « Transition suivante ▶ » dans le mix (il faut `MainViewModel`, hors
  lot) ; repeindre la clé `Brush.Wave.Body.Next` des skins (le voice track s'en sert encore, le mix passe aux clés neutres) ; des capitales
  sur les boutons du résultat (« Réécouter », « Nouvelle prise », « Valider » sont des actions de fenêtre, pas d'antenne ; le bandeau
  d'étapes garde ses noms courts en capitales, lus d'un coup d'œil).

## Complément du 2026-11-07 — barre de titre du poste et ordre des stations (retour : « un affichage plus sympa, et une préférence station, la mienne en premier »)

Constat sur le poste Avalonia relié : le nom de la station et le compte, trois boutons de station sans lien entre eux (la station ouverte
seulement soulignée de bleu), le choix Télécommande / Studio local, « Se déconnecter » et le mode AUTO se suivaient sans groupes ; à 1280 px
avec plus de trois stations, la liaison et l'heure sortaient de la barre (captures avant / après des tests `TitleBarShots`).

**Décision — la barre de titre en groupes**, lus de gauche à droite, chaque contrôle haut de 30 px :
- **où et qui** : la station ouverte, et le compte avec son rôle (le rôle se replie sous 1500 px, il reste dans l'infobulle) ; un filet sépare ce
  bloc du reste ;
- **les stations du compte**, en **une seule piste** creusée (`Border.titletrack`, fond `Brush.Bg`) : la station ouverte ressort en relief
  (`Brush.Layer4`, filet `Brush.Info.Line`, texte primaire), les autres en texte secondaire ;
- **l'antenne** : le mode (AUTO / ASSIST / LIVE, aplat plein), puis Télécommande · Studio local dans la même piste que les stations, puis EN
  PAUSE et MICRO OUVERT quand ils valent ;
- au milieu, hors de l'écran Antenne, **ce qui est à l'antenne** (ON AIR, titre raccourci d'abord, reste) ;
- **outils** (Détacher, palette), **liaison**, **heure**, et **Se déconnecter** au bout : c'est la fin de la session, à sa place habituelle.
- Classes propres à la barre (`titletrack`, `stationchip`, `titleseg`, `titletool`, `Pill.title`) : jamais `segment`, la classe des contrôles
  segmentés de l'application qu'un style de la barre écrasait (`AirModeSegmentTests`). Rien qu'avec les jetons : les thèmes sur mesure
  (ADR-0050 du serveur) suivent, contrastes vérifiés sur quatre thèmes.

**Décision — un point d'état par station, jamais seul** (`StationIndicator`). Vert plein : à l'antenne ; bleu en anneau : démarrage ou arrêt ;
ambre : arrêtée ou en attente (anneau), en pause, rien à l'antenne, liaison perdue, session expirée ; rose plein : en erreur, silence ; gris en
anneau : inconnu (serveur 1.14). L'anneau dit « l'antenne ne tourne pas » sans la couleur ; l'état s'écrit toujours dans l'infobulle, le nom
accessible (« ROCK, À L'ANTENNE ») et la liste « +N ». La station ouverte suit ce que le poste sait vraiment (`MainViewModel` : session,
liaison, hébergement, alerte SILENCE, pause, élément à l'antenne, mode) ; les autres, l'hébergement de leur antenne que donne la liste des
stations (contrat 1.15), relue toutes les 30 s (`AntennaSwitchOptions.ReadStations`, en place : une station reste le même objet).

**Décision — les stations passent avant les libellés.** La vue calcule combien de stations tiennent dans la place qui reste
(`ShellView.FitStations`, `StationStripFit` : largeurs mesurées, celles jamais affichées estimées d'après leur code), la station ouverte toujours
visible, les autres derrière **« +N »** (liste avec nom et état ; un choix la ferme après la commande). Les libellés se replient avant :
Détacher et « Rechercher une action » sous 2400 px, Se déconnecter et la liaison qui va bien (la bande d'état écrit TECHNIQUE OK) sous 1900 px,
le rôle du compte, les touches de la palette et le titre à l'antenne sous 1500 px. La place du rappel de l'antenne n'est réservée que quand il
est affiché : à l'écran Antenne, elle revient aux stations. Vérifié sans débordement ni chevauchement à 1280, 1600 et 1920 px, avec 1, 3, 3
longs et 9 stations, à l'écran Antenne et ailleurs.

**Décision — l'ordre des stations est celui du poste**, `ClientConfig.StationOrder` (codes de station, sans regard à la casse ; règles dans
`StationOrdering`) : les stations rangées d'abord, une station inconnue ensuite dans l'ordre du serveur ; le code d'une station absente du compte
reste, à sa place, pour le jour où elle revient (autre compte sur ce poste, station réactivée). Pourquoi par poste et pas par compte : un poste
est le plus souvent celui d'un studio, donc d'une station (chaque studio veut sa station en premier, quel que soit l'animateur) ; c'est le
modèle des autres préférences du poste (raccourcis, thème, place des fenêtres) ; il vaut avant la connexion, pour l'écran de connexion ;
aucun changement d'API (un ordre par compte demanderait une route et un contrat de plus côté serveur et côté poste). La liste partagée par l'écran
de connexion et la barre est remise dans cet ordre (`ConnectViewModel.FillStations`).

**Décision — ranger à la souris, au menu ou dans Paramètres, enregistré tout de suite** : glisser une station de côté (`StationStripDrag`,
pendant horizontal de `ListRowDrag` : même seuil de 6 px, un trait d'insertion `Brush.Cue` dans l'intervalle, un glisser ne clique jamais,
Échap annule) ; clic droit : Mettre en premier, Décaler à gauche, Décaler à droite, Ordre des stations… ; Paramètres › Connexion au serveur ›
Ordre des stations (glisser avec `ListRowDrag`, flèches, Mettre en premier ; la palette y mène aussi). Hors du brouillon des Paramètres, comme
un thème gardé : `client.json` est réécrit au geste, et rien n'allume « non enregistré ».

**Décision — au démarrage** : l'écran de connexion propose la **dernière station ouverte** sur ce poste (continuité : on revient où l'on était),
sinon **la première de l'ordre** (premier lancement, autre compte, dernière station retirée du compte) ; avant, c'était la première du serveur.

**Écarté** : un ordre par compte (API et contrat en plus, pour un besoin de studio) ; l'état AUTO / ASSIST / LIVE des autres stations (il
faudrait lire l'état d'antenne de chacune en continu) ; la liste déroulante « Toutes » au-delà de quatre stations (remplacée par « +N », qui
n'apparaît que faute de place) ; un nombre fixe de stations visibles par largeur (des codes longs débordaient).

Tests : `TitleBarTests` (règles de l'ordre, rangement par le view model et `client.json`, redémarrage et station proposée, état écrit de chaque
station, relecture de la liste, glisser à la souris dans la fenêtre headless, clic qui change toujours de station, menu, liste « +N »,
Paramètres, aucun débordement aux trois tailles), `TitleBarShots` (captures avant / après dans `RADIO_SHOTS_DIR_TITLEBAR`, quatre thèmes),
`AntennaSwitcherTests` mis à jour.
