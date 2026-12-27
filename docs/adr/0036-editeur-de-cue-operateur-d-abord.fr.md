# ADR-0036 — Éditeur de cue « opérateur d'abord » : une colonne, un transport, cinq boutons, le reste sous « Avancé »

[English](0036-editeur-de-cue-operateur-d-abord.md) · **Français**

> [!NOTE]
> Décision écrite pour le premier poste studio, remplacé depuis par le poste Avalonia (`src/Client/Radio.Client.Desktop`). Les choix d'ergonomie valent toujours ;
> les fichiers, contrôles et classes cités ici peuvent avoir changé de nom ou disparu.

**Date** : 2026-09-23 · **Statut** : accepté · **Origine** : retour de l'exploitant en télécommande sur le serveur d'essai (« Espace = play/pause ; je ne vois
pas la barre qui se déplace pour voir où on en est ; il faudrait refaire un gros rework UX sur le cue car c'est très mal agencé et trop
d'info »). Complète l'ADR-0034 (dont rien n'est supprimé : tout est réagencé).

## Contexte
La passe ADR-0034 a ajouté les gestes mAirList (curseur puis touche, temps éditables, annulation, écoute par marqueur) mais la fenêtre
empilait tout au même niveau : en-tête à cinq badges (LUFS, ReplayGain, durées), volet droit de 700 px avec douze lignes de six boutons,
panneau RACCOURCIS, légende des zones, deux rangées de transport, ligne de statut à rallonge. La tête de lecture (1,5 px, temps dans la
règle) se perdait dans les étiquettes. Un opérateur qui vient de mAirList cherche trois choses : entendre, voir où il en est, poser.

## Décision
- **Une colonne, sept bandes** : titre (« Artiste — Titre », durée effective, ● si non enregistré) · forme d'onde pleine largeur qui prend
  toute la hauteur (≥ 45 % de la fenêtre, vérifié par le test de fumée) · transport centré · cinq boutons de marqueurs · une ligne
  d'options · « Avancé » replié · pied. Aucun volet latéral, aucune légende (une infobulle sur l'onde suffit).
- **Tête de lecture** : trait de 2 px dans `Brush.Text.Primary` (≥ 7:1 sur les surfaces dans chaque skin), triangle, bulle de temps sous
  le triangle ; elle suit `ICueStore.PositionMs` à chaque tic et l'onde défile à 90 % (inchangé). Drapeaux de marqueurs à 1 px au repos,
  teintes des zones et grille adoucies pour que la tête et l'onde priment.
- **Transport** : ⏹ DÉPART (arrêt, retour là où la dernière lecture a démarré) · ▶/⏸ avec la position en gros mono « 00:12.3 » et le reste
  « −02:41 » jusqu'au cue-out (Espace) · ▶ INTRO (Ctrl+I) · ▶ FIN (Ctrl+O : 3 s avant le segue jusqu'au cue-out, comme le passage à
  l'antenne ; Ctrl+E garde les 5 dernières secondes). Zoom − / + / Ajuster à droite de la même ligne.
- **Espace = lecture / pause quel que soit le focus** : la fenêtre décide en `PreviewKeyDown` (règle pure `CueKeyRouting`, testée sans interface) ;
  un bouton focalisé ne l'avale jamais, seuls les champs de temps du volet Avancé gardent leurs touches pendant la saisie. La pause laisse le
  curseur en place, Espace reprend là ; un clic sur l'onde en lecture y fait sauter la pré-écoute.
- **État du transport écrit** (`CueTransportState` : Downloading / Ready / Playing / Unavailable) : pendant que `LocalizingCueStore` rapatrie
  un FLAC, le transport est grisé et dit « Téléchargement du fichier… » ; fichier absent ou pas de bus PFL : « Pré-écoute indisponible :
  raison ». Rien n'est écrit quand tout va bien.
- **Cinq boutons IN · INTRO · OUTRO · SEGUE · OUT** (72 px, pastille de couleur + libellé + lettre, temps en mono, « manuel » si surchargé,
  cadre quand sélectionné, ⚠ avec le message en infobulle si incohérent) : clic = poser au curseur, clic droit = Poser au curseur / Aller au
  marqueur / Écouter / Automatique ou Effacer, ◀ ▶ ±100 ms apparaissent au survol. Les lettres I O R S N… et 1–5 restent.
- **Une ligne d'options** : FONDU DE SORTIE en segments 0 · 1 · 2 · 3 · 5 s (valeur écrite à côté, utile après F), GAIN −1 · −0,1 · valeur ·
  +0,1 · +1 · AUTO, « Avancé ▸ », « ? » (bulle des raccourcis, Échap la ferme).
- **« Avancé »** (replié par défaut, mémorisé par poste dans `%LocalAppData%\RadioPlayout\cue-editor.json`) : la table complète des douze
  marqueurs avec champs mm:ss.mmm, origine, ◉ → ◀ ▶ écouter AUTO / EFFACER et erreur en ligne ; hook (écoute, fondu), boucle, FICHIER /
  ANTENNE / SONIE / ReplayGain, Zoom sur le marqueur, Tout annuler.
- **Pied** : Annuler (Ctrl+Z, actif seulement s'il y a quelque chose à annuler), Fermer (Échap), Enregistrer (Ctrl+S), Enregistrer et fermer
  (Entrée, primaire). Statut et erreurs seulement quand il y a quelque chose à dire.

## Écarté
- Retour automatique au départ en fin d'extrait (mAirList) : la tête reste où l'écoute s'est arrêtée, ⏹ ramène au départ ; cohérent avec la
  pause et sans surprise quand on pose un marqueur juste après l'écoute.
- Cacher les drapeaux HOOK / BOUCLE / ANCRE hors « Avancé » : ils ne sont dessinés que s'ils existent, et un hook posé doit rester visible.
- `WindowHeader` commun : la ligne de titre de cet éditeur n'a ni actions ni sous-titre ; un `TextBlock` suffit.

## Conséquences
- `CueEditorViewModel` : `TransportState`, `IsTransportEnabled`, `TransportText`, `UnavailableReason`, `HeaderText`, `TransportPositionText`,
  `RemainingText`, `FadeOutShortText`, `MainMarkers`, `ShowAdvanced`, `ReturnToStartCommand` ; `MarkerRowViewModel.ShortLabel` / `ResetMenuLabel`.
  `CueEditorSettings` (poste), `Converters/CueConverters.cs` (`IntEqualsConverter`, `BoolToHiddenConverter`), `CueKeyRouting` / `CueKeyRoute`.
- Changement de sens : Ctrl+O écoute 3 s avant le segue (5 s auparavant). Tests client : 245 → 283 ; la fenêtre entière est rendue hors écran
  dans chaque skin du catalogue (découverts sur le disque), volet Avancé replié et déplié.

## Complément du 2026-09-23 — rendu de la forme d'onde (retour : « il faudrait peaufiner la forme d'onde de manière générale »)
- **Un seul moteur** pour l'éditeur de cue, les decks et l'éditeur de mix : `WaveformSampler` (mathématiques pures, testées sans interface) et
  `WaveformGeometry` (figures). La base ne change pas : un pic par colonne de 20 ms, un octet, pas de RMS (ADR-0009).
- **Échantillonnage par pixel physique** (DPI pris en compte) : dézoomé, chaque pixel prend le **max** des colonnes couvertes (aucune crête
  perdue) ; zoomé au-delà de la résolution des données, une **courbe de Catmull-Rom** passe par les centres des colonnes, évaluée par pixel
  et bornée à [0, 1] — jamais de marches. L'enveloppe est **une figure fermée symétrique** (haut puis bas), figée, anti-crénelée.
- **Deux couches de dessin** : enveloppe des pics légère (`Brush.Wave.Envelope`, translucide) et **corps** dense (`Brush.Wave.Body`) =
  moyenne glissante de l'enveloppe sur 5 colonnes à 0,65, jamais au-dessus de l'enveloppe : il suggère le poids RMS du signal sans le stocker.
  Dégradé vertical discret sur le corps (même couleur, alpha 0,8 → 1 → 0,8 : lecture du signal, pas décoration ; seule exception à
  l'interdit des dégradés). Axe de 1 px (`Brush.Wave.Center`), grille, règle et drapeaux alignés au pixel par `GuidelineSet`
  (`UseLayoutRounding`, `SnapsToDevicePixels`) ; l'onde elle-même reste anti-crénelée.
- **Vue normalisée** par défaut : le pic du fichier occupe toute la hauteur (un titre doux reste lisible), calculée sur tout le fichier
  donc identique à tous les zooms ; « Vue normalisée » se décoche dans « Avancé » (échelle 1:1), mémorisé par poste
  (`CueEditorSettings.WaveNormalized`) ; l'infobulle de l'onde dit l'échelle en vigueur.
- **Zones** : hors cue-in / cue-out nettement éteint (`Brush.Wave.Dim`, voile clair dans le skin Bureau clair), intro / outro / hook / boucle /
  segue en teintes plus discrètes qu'avant. **Decks** : la partie jouée est redessinée dans une teinte éteinte (`Brush.Wave.Played`, ≥ 3:1 sur
  le fond) et la partie restante reste vive — progression dans l'onde comme les players mAirList ; segue et fin en 2 px ; pas de règle.
- **Règle adaptative** : pas choisi parmi 0,1 s · 0,5 s · 1 s · 5 s · 10 s · 30 s · 1 min · 2 min · 5 min · 10 min · 30 min · 1 h, le plus fin
  qui laisse la largeur d'une étiquette + 18 px entre deux étiquettes (jamais de chevauchement, testé pour 300 → 3 840 px et 1 s → 1 h) ;
  étiquettes `mm:ss`, dixièmes quand le pas est < 1 s. Drapeaux et étiquettes gardent leurs deux rangées, au-dessus de l'onde ; la tête
  de lecture toujours au-dessus.
- **Performance** : deux `DrawingVisual` enfants. La couche statique (grille, onde, zones, rampe, règle, vue d'ensemble) n'est rendue que sur
  changement de données, fenêtre, taille, marqueur, normalisation ou skin (sonde `SetResourceReference` sur `Brush.Wave.Body`) ; la couche
  dynamique (partie jouée, drapeaux, tête, survol, focus) est la seule touchée par un tic à 25 Hz. Cache de géométrie par (pics, fenêtre,
  pixels, hauteur, normalisation, DPI), textes mis en forme en cache. Testé : 25 tics = 0 rendu statique.
- **Éditeur de mix** : mêmes figures sur les deux lanes (précédent `Brush.Wave.Body`, suivant `Brush.Wave.Body.Next`), et dans la zone de
  chevauchement l'autre piste apparaît en transparence sur chaque lane ; blanc en dur des rampes remplacé par le texte primaire du skin.
- **Skin** : sept clés additives dans `Colors.xaml` et chaque skin (`Brush.Wave.Body`, `.Envelope`, `.Body.Next`, `.Envelope.Next`, `.Played`,
  `.Center`, `.Dim`), aucune clé existante modifiée ; contraste corps et joué ≥ 3:1 sur `Surface.1`, tête de lecture ≥ 7:1, vérifié par
  `DesignSystemTests` dans les trois skins.
- Tests : `WaveformSamplerTests` (max, courbe lisse, corps, normalisation, pas de règle, joué / restant), `WaveformRenderingSmokeTests`
  (éditeur de cue à 3 tailles × 4 zooms, deck compact, éditeur de mix, dans chaque skin trouvé sur le disque, géométrie non vide, couche
  statique intacte au tic, redessinée au changement de skin).

## Complément du 2026-10-01 — refonte 2026-10, lot D (audit § 13 ; détail dans l'ADR-0022, complément lot D)
- **Un format** : `CueTime.Format` délègue à `TimeText.Precise(ms, 2)` (« 2:35.12 » au lieu de « 02:35.120 ») ; la saisie garde les
  millièmes ; le reste suit le deck (« −2:22 ») ; la règle de l'onde passe en `m:ss`. Le centième suffit à l'oreille, la milliseconde reste en
  base : un champ réécrit au centième ne déplace pas le marqueur.
- **Le glossaire à l'écran** : Début, Intro, Outro, Enchaînement, Fin, Extrait, Boucle, Ancre (boutons, lignes d'« Avancé », drapeaux) ; les
  messages de `CueRules` sont traduits à l'affichage (`CueEditorViewModel.Say`), le cœur partagé avec le serveur n'est pas touché.
- **Touches au sens commun** : flèches 100 ms / Maj 1 s / Ctrl 10 ms (les pas du mix), écoutes Maj+N / Maj+S / Maj+O,
  F1 ouvre l'aide (la bulle « ? » disparaît) ; Ctrl+I, Ctrl+O, Ctrl+E ne sont plus pris.
- **Pied commun** : statut ou erreur ambre · Fermer · « Enregistrer et fermer » (Entrée), seul vert ; « ↶ Annuler » rejoint la ligne
  d'options ; fondu de sortie « Aucun » au lieu de « 0 » + « coupe ».

## Complément du 2026-12-01 — supprimer un marqueur (contrat 1.37)

**Retour utilisateur** : « pouvoir supprimer un point comme l'outro ». Jusqu'ici Suppr rendait à la fin d'intro, à l'outro et à
l'enchaînement leur valeur automatique, et ne les effaçait que si l'analyse n'en avait pas trouvé : un titre analysé ne pouvait pas être
« sans outro ».

**Décision** (contrat et règle d'effectivité : complément ADR-0009 du 2026-12-01) :
- **Deux gestes séparés** pour la fin d'intro, l'outro et l'enchaînement : **« Revenir à l'automatique »** (bouton « Auto », Maj+Suppr ou
  Maj+Retour arrière : la valeur de l'analyse, ou rien) et **« Supprimer »** (corbeille sur les trois boutons principaux et dans le tableau
  « Avancé », Suppr ou Retour arrière : le marqueur est absent, même si l'analyse en propose un ; origine « supprimé »). Le début et la fin
  n'ont jamais « Supprimer » ; pour eux et pour les marqueurs étendus, Suppr garde son effet d'avant (retour à l'automatique ou effacement).
  Poser le marqueur (touche, glisser, saisie) annule la suppression ; Ctrl+Z aussi.
- **Suppr devient « Supprimer »** : c'est le geste que l'opérateur essayait. Le retour à l'automatique passe sur Maj+Suppr (et reste sur le
  bouton « Auto »). Le changement est visible (« supprimé », marqueur absent de la forme d'onde) et ne s'écrit qu'à l'enregistrement.
- **Serveur trop ancien** (`ServerContractMinor` < `CueNoneRules.FirstContractMinor`, 37) : il ignorerait le drapeau et remettrait
  l'automatique. La corbeille est grisée, son infobulle dit pourquoi (`CueNoneRules.TooOld`) ; Suppr fait l'ancien retour à l'automatique
  et le statut le dit. Le poste n'envoie alors pas les drapeaux (`null`). Magasin : `ICueStore.NoneUnavailableReason`.
- **Éditeur ouvert depuis l'Antenne** (repères d'une ligne, `PlaylistLineCueStore`) : la ligne reçoit les valeurs effectives (enchaînement
  absent compris) ; « Supprimer » suit la médiathèque d'une ligne qui en vient, pour ne jamais écrire dans la fiche un « aucun » qu'un
  serveur ancien ignorerait.

### Complément du 2026-12-01 (relecture indépendante)

- **« Aucun » ne part que si l'opérateur l'a demandé.** Le poste envoie, pour la fin d'intro, l'outro et l'enchaînement : vrai pour un marqueur
  supprimé, faux pour un marqueur ramené à l'automatique dans la session, **null pour un marqueur non touché** (inchangé, côté serveur comme côté
  ligne). Avant correction, une ligne générée avant l'analyse (sans outro ni enchaînement) s'affichait « supprimé » et, « Enregistrer aussi dans la
  médiathèque » coché, écrivait « aucun » dans la fiche : toutes les heures suivantes passaient le titre sans fondu enchaîné.
- **Ligne de playlist** (`PlaylistLineCueStore`) : « aucun » ne vient que de la fiche. Une ligne à qui il manque un marqueur s'affiche « non posé »
  (« Auto » le remet) ; un marqueur non touché garde la valeur de la ligne à l'enregistrement, au lieu de recevoir celle de l'analyse (y compris face
  à un serveur de moins de 1.37, où l'écran ne promet jamais « supprimé »).
- **Rien à supprimer** : Suppr sur un marqueur absent ne modifie rien et le dit.
- **Portée écrite honnêtement** : depuis la médiathèque, la fiche vaut pour les prochaines générations, les heures déjà planifiées gardent leurs
  repères ; depuis l'Antenne, la ligne change tout de suite. Sans enchaînement, le fondu de sortie ne joue pas, et l'éditeur le dit.
- **Deck d'antenne** : il affiche les repères que la ligne joue (`PlaylistItemViewModel.Cues`, ceux du moteur) au lieu de ceux de la fiche, et les
  relit quand ses repères changent : retouche depuis l'éditeur, autre poste, voix posée (`LiveStationBinder` → `MainViewModel.OnLineCuesChanged`).
  Les lignes du serveur ne transportent pas les marqueurs étendus : intro 2 et 3 (si la ligne a une fin d'intro), extrait, boucle et ancre viennent
  de la fiche (`MainViewModel.DeckCues`), pour que le décompte « INTRO 2 / INTRO 3 » reste. Sans repères de ligne (démonstration), ceux de la fiche.
- Accessibilité : chaque corbeille porte son nom (« Supprimer l'enchaînement »…).

## Complément du 2026-12-01 — saisir un marqueur à la souris
- Retour d'exploitation : ajuster le point de mix à la souris demandait de viser le trait à 8 px près. La **prise** d'un drapeau (éditeur
  de cue, `WaveformEditor`) et d'une poignée (éditeur de mix, `MixTimeline`, 10 px jusqu'ici) passe à **12 px de chaque côté**, soit une cible
  de 24 px, le minimum du WCAG 2.5.8 (`WaveRender.GrabHalfWidth`, une seule valeur pour les deux éditeurs).
- **La prise se voit** : au survol et pendant le glisser, une bande de 24 px dans la couleur du marqueur montre où il se saisit (le curseur
  devient ↔, comme avant) ; la languette au pied du drapeau s'élargit (14 × 16 px) et porte deux stries de prise.
- **Marqueurs voisins** : le plus proche du pointeur est pris ; à égalité (marqueurs confondus, pointeur à mi-chemin), le marqueur déjà
  choisi reste sous la main au lieu du dernier dessiné. Contrepartie : un clic à moins de 12 px d'un drapeau le choisit au lieu de déplacer
  le curseur (clic un peu plus loin, ou flèches). Tests : `MarkerGrabTests` (headless).

## Complément du 2026-12-01 — écouter exactement depuis le point
- Retour d'exploitation : l'écoute d'un marqueur part toujours un peu avant (P : 3 s avant, 5 s avant la fin ; Maj+S : 3 s avant
  l'enchaînement), on n'entend pas le point lui-même. **Maj+P** et le bouton **▶ Depuis le marqueur** écoutent exactement à partir du
  marqueur choisi (`PlayFromSelected`, qui existait sans bouton ni touche) ; la lecture continue comme depuis le curseur, Espace l'arrête.
  P garde l'extrait d'antenne avec son avance. Un marqueur non posé le dit (« Marqueur non posé ») au lieu de partir du début.
- Maj+P suit la règle « Maj + la lettre écoute » ; il est ajouté à l'inventaire (`ShortcutCatalog.Uses`), sans contradiction avec la table
  des sens (P ou Maj+P ne sont fixés nulle part ailleurs dans l'éditeur). Tests : `ListenFromPointTests`.
