# Système de design « Studio sombre pro »

[English](design-system.md) · **Français**

Le poste (Avalonia 11) n'utilise que les jetons, les styles et les contrôles décrits ici, dans `src/Client/Radio.Client.Desktop/Design/` et `Controls/`. Le
[vocabulaire](vocabulaire.fr.md) et les [règles T1 à T12](PRINCIPES.fr.md) disent comment s'en servir. Aucune couleur, aucun nom, aucun logo de station dans le système
de design : la marque reste « Radio Playout ».

L'esprit : une console de diffusion haut de gamme. Fond noir profond, surfaces en couches à peine plus claires, filets d'un pixel, couleur réservée
aux états d'antenne, une seule très grande heure par écran, chiffres à chasse fixe. Rien ne bouge sur le chemin d'antenne.

## Fichiers

| Fichier | Contenu |
|---|---|
| `Design/Tokens.axaml` | couleurs, pinceaux, polices, tailles de texte, grille de 4 px, rayons, durées, ombres |
| `Design/FluentOverrides.axaml` | clés du thème Fluent d'Avalonia remappées sur les jetons (champs, listes, barres de défilement, interrupteurs, infobulles) |
| `Radio.Contracts/ThemeManifest.cs` | **tout pinceau ajouté ici doit l'être là** : le manifeste des thèmes sur mesure (rôle, valeur d'origine, groupe, proposé / calculé / fixe), comparé aux deux fichiers par un test (`ThemeManifestTests`). Voir [ADR-0050](../adr/0050-theme-sur-mesure.fr.md). |
| `Design/ThemeApplier.cs` | applique un thème : change la couleur des pinceaux en place, tout l'écran suit à chaud |
| `Design/Icons.axaml` | les icônes Lucide en `StreamGeometry` (`Icon.<nom>`), générées par `Design/Icons/source/svg2axaml.mjs` |
| `Design/Styles/Typography.axaml` | classes de texte |
| `Design/Styles/Buttons.axaml` | boutons, contrôle segmenté |
| `Design/Styles/Controls.axaml` | surfaces, puces, grand compteur, état vide, listes denses, champs, focus |
| `Design/Styles/Motion.axaml` | transitions (chargées seulement si le poste accepte les animations) |
| `Design/Fonts/` | Inter 4.1 et JetBrains Mono 2.304 (Regular, Medium, SemiBold, Bold) + licences SIL OFL 1.1 |
| `Design/Icons/LICENSE-Lucide.txt` | licence ISC de Lucide |

## Surfaces

| Jeton | Valeur | Usage |
|---|---|---|
| `Color.Bg` | `#0A0C0F` | fond de fenêtre, zones « creusées » (onde des decks) |
| `Color.Layer1` | `#11141A` | barre de titre, rail, bande d'état, panneaux (playlist, cartoucheur, barre d'antenne) |
| `Color.Layer2` | `#171B22` | cartes (decks, prochaine heure fixe), bandeaux |
| `Color.Layer3` | `#1E232B` | élément relevé : bouton, champ, survol |
| `Color.Layer4` / `Layer5` | `#272D37` / `#313845` | appuyé, sélection neutre |
| `Color.Hairline` / `.Strong` | `#20252E` / `#2D3440` | filets d'un pixel |

Élévation : pas d'ombre sur les cartes (un filet suffit) ; ombre unique `Shadow.Popup` pour ce qui flotte (palette, dialogue, bandeaux).

## Couleurs d'état (les mêmes partout)

Chaque état a quatre jetons : `X` (texte et trait sur fond sombre), `X.Fill` (aplat), `X.OnFill` (libellé sur l'aplat), `X.Soft` (fond teinté).
Ces couleurs sont fixes : aucun thème sur mesure ne les change ([ADR-0050](../adr/0050-theme-sur-mesure.fr.md)) ; ce sont les fonds qui s'assombrissent s'il le faut. Le rouge leur est réservé : l'accent d'un thème n'y entre pas.

| État | `X` | `X.Fill` / `X.OnFill` | Sens |
|---|---|---|---|
| **ON AIR** | `#FF4A4A` | `#D41F2B` / blanc | ce qui est à l'antenne |
| **PRÊT** (suivant) | `#34D27B` | `#1FA65E` / `#03140A` | ce qui part ensuite, PLAY NEXT |
| **CUE / PFL** | `#4D9BFF` | `#2468D1` / blanc | pré-écoute au casque, accent d'interaction |
| **Attention** | `#FFB224` | `#FFB224` / `#1A1100` | alerte non bloquante, FADE, heure fixe |
| **Panne** | `#FF5C8A` | `#D6295E` / blanc | erreur, fichier manquant, sortie coupée (rose : jamais confondu avec ON AIR) |
| **AUTO** | `#22C7E8` | aplat / `#03161B` | mode d'antenne, verrou du transport |
| **ASSIST** | `#A98BFF` | aplat / `#120A26` | mode d'antenne |
| **LIVE** | `#FF8A3D` | aplat / `#1F0E02` | mode d'antenne |

Natures d'éléments : `Color.Type.*` (musique, jingle, pub, info, voice track, tapis, extraits, flux, commande), toujours dans une pastille
libellée (MUS, JIN, PUB…), jamais seules.

**Accessibilité** : tout texte d'état atteint 4,5:1 sur `Bg` à `Layer3`, tout libellé sur aplat 4,5:1 (test `Text_tokens_meet_wcag_aa_on_every_surface`).
**La couleur ne porte jamais seule une information** : chaque état est écrit (ON AIR, PRÊT, BLOQUÉ, MANQUANT…) ou accompagné d'une icône
(cadenas du verrou AUTO, triangle d'alerte).

## Typographie

- **Inter** pour l'interface ; **JetBrains Mono** pour toute heure, durée, reste et raccourci (chiffres à chasse fixe : une heure qui défile ne
  bouge pas). Police par défaut posée au démarrage (`Program.Fonts()`), aucune police système requise.
- Échelle dense de régie : `Micro` 10 · `Caption` 11 · `Small` 12 · `Body` 13 · `Title` 15 · `Heading` 20 · `Display` 30 · **`Hero` 84** (une seule
  par écran : le reste à l'antenne, dans le deck à l'antenne de l'écran Antenne, de 54 à 120 px selon la place : `AntenneMetrics`).
- Classes : `overline` (petites capitales écrites, interlettrage 1,1), `caption`, `small`, `body`, `strong`, `secondary`, `muted`, `title`,
  `heading`, `display`, `mono`, `time`, `time-lg`, `kbd`, et les couleurs `onair`, `ready`, `cue`, `warning`, `error`.
- Casse (T12) : aucune transformation par style ; les capitales s'écrivent dans le texte (états, modes, boutons d'antenne).

## Grille, rayons, mouvement, focus

- **Grille de 4 px** : `Space.1` … `Space.8` (4, 8, 12, 16, 20, 24, 32).
- **Rayons** : `Radius.Sm` 6 (boutons, champs, puces), `Radius.Md` 10 (cartes, grands boutons d'antenne, cases du cartoucheur), `Radius.Lg` 14 (panneaux, dialogues).
- **Tailles** : contrôle 32 px, petit 26 px, bouton d'antenne 56 px, ligne de playlist compacte, de 28 à 35 px selon la place (`AntenneMetrics`), rail 84 px, barre de titre 44 px, bande d'état 30 px.
- **Mouvement** : 120 ms (`Motion.Fast`, survols), 150 ms, 180 ms (`Motion.Slow`, apparition des calques). Jamais sur le chemin d'antenne
  (départ, fondu, stop, compteurs). « Afficher les animations » désactivé dans Windows, ou `RADIO_REDUCED_MOTION=1` : `Motion.axaml` n'est pas chargé,
  les squelettes restent fixes.
- **Focus** : anneau de 2 px `Color.Focus` (`#9CC2FF`) au clavier seulement (`:focus-visible`), décalé de 3 px.

## Icônes

Jeu **Lucide** (ISC), trait de 2 dans une grille 24 × 24, dessiné par le contrôle `Icon` à toute taille, couleur héritée du texte. Clés `Icon.<nom>`
(`Icon.radio-tower`, `Icon.skip-forward`, `Icon.headphones`, `Icon.lock`…). Ajouter une icône : ajouter son nom à `Design/Icons/source/icons.txt`,
télécharger le SVG de la même version (`lucide-static`), relancer `svg2axaml.mjs` (le test `Every_icon_path_parses` vérifie le résultat).

## Contrôles

| Contrôle | Rôle |
|---|---|
| Boutons `primary`, défaut (secondaire), `ghost`, `destructive`, `small`, `icon` | actions ; désactivé = atténué, raison en infobulle (`ToolTip.ShowOnDisabled`) |
| Boutons d'antenne `air playnext` / `air fade` / `air stop` | 56 px, icône + libellé + touche (Espace, F10, F12) ; cadenas en AUTO |
| Contrôle segmenté (`Border.segmented` + `Button.segment`, `.selected`, `.auto` / `.assist` / `.live`) | modes d'antenne, SOLO / MIX |
| `Pill` (ton : ok, info, warning, error, onair, ready, cue, auto, assist, live, neutral ; `Solid`) | états, puces techniques, badges |
| `ToggleSwitch` (Fluent recoloré) | interrupteurs |
| `ListenVolumeSlider` | volume d'écoute au casque : pastille avec le haut-parleur (clic : couper, reclic : le niveau d'avant), rampe de barres qui montent (`VolumeBars`, 84 px, 46 px en classe `tight`) sous un vrai curseur transparent, pourcentage à chasse fixe, dB en infobulle, molette ±5 % ; même contrôle sur tous les écrans qui écoutent |
| `LevelMeter` | vumètre stéréo vertical ou horizontal : crête, RMS, maintien 1,5 s puis chute 20 dB/s, échelle IEC 60268-18, zones −9 / −3 dBFS |
| `Waveform` | moteur d'onde unique (pics de la base, `WaveformSampler`) : deck (part jouée éteinte, marqueurs intro / outro / enchaînement, tête de lecture) ; fenêtre zoomée et défilable (`ViewStartMs`, `ViewLengthMs`), grille et règle graduée, hors cue éteint, vue normalisée ou 1:1, onde construite en direct (`PeakCount`, `PeaksVersion`), rien avant un instant (`VisibleFromMs`) |
| `WaveformEditor` | onde éditable du cue : vue d'ensemble, deux rangées d'étiquettes de drapeaux (nom écrit), `Waveform` en couche statique, zones, rampe du fondu, poignées, tête de lecture et son temps, survol ; souris : curseur, parcourir, glisser un drapeau, molette, Ctrl+molette (zoom), panoramique |
| `MixTimeline` | transition du mix : deux `Waveform` sur un axe commun, chevauchement teinté, rampes, cinq poignées nommées avec languette, règle relative à l'enchaînement |
| `VoiceTrackTimeline`, `VoiceOverTimeline` | lignes de temps du voice track (trois pistes : A, voix, B) et de la voix posée (élément, courbe de baisse, voix) ; gouttière de noms et d'états écrits (« ● REC », « en attente »), blocs à glisser |
| `WaveRender` | briques communes : règle (absolue « 1:05 » ou relative « −10 s · 0 · +5 s »), étiquettes de drapeau, bulles de temps, tête de lecture |
| `ClockWheel` | cadran d'une horloge de programmation : l'heure (60:00 ou la cible d'un écran) en anneau, créneaux en arcs à la couleur de leur nature ou de leur catégorie (durée estimée atténuée), repères en traits ambres, trous en pointillés, débordement en rose sur un anneau extérieur, graduations 0 · 15 · 30 · 45 ; le total et l'état (À L'HEURE, MANQUE, DÉBORDE) sont écrits au centre par la vue, jamais la couleur seule |
| `PigeTimeline` | frise d'une pige : l'heure en une bande (graduations toutes les 5 min, heures écrites à 0, 15, 30, 45, 60), partie écoutée teintée CUE, tête de lecture CUE, extrait en bande ambre bornée de deux traits (le texte de l'extrait est écrit à côté par l'écran) ; clic ou glisser = aller à cette position |
| `BigTime` | grand compteur à chasse fixe, tons Normal / Warning (sous 10 s) / Critical (sous 3 s), jamais clignotant |
| Bandeaux (toasts) | `ToastService` : information 4 s, alerte 6 s, panne 9 s ; survol = pause ; au plus 4 |
| `EmptyState`, `Skeleton` | état vide utile (ce qui manque, où le trouver) ; chargement |
| Liste dense virtualisée (`ListBox.dense`) | playlist ; `VirtualizingStackPanel` d'Avalonia (MIT) |

Motifs communs :

- **Bas du rail** : Paramètres et Aide (ce qui concerne le poste lui-même), séparés des écrans d'exploitation par un filet ; sous 820 px de
  haut, toutes les entrées du rail passent à 48 px (icône 18) pour que toutes les entrées tiennent en 1280 × 720.
- **Navigation verticale de sections** (`Button.navpage`, Paramètres) : même langage que les onglets de la Programmation (couche 4 et liseré
  CUE à gauche pour la section choisie), geste Alt+n écrit à droite (masqué sous 1400 px) ; un encart « Réglages de la station » en bas
  renvoie à l'administration du serveur.
- **Bandeau de capture** (`Border.capture`, fond CUE doux) : une saisie qui attend un geste (touche à capturer, écoute ou apprentissage de la
  console) l'écrit en toutes lettres avec son « Abandonner » ; Échap fait de même.
- **Cases d'heure** (`Button.hourcell`, Piges) : l'heure en chiffres à chasse fixe, la taille, l'état écrit (EN COURS en rouge antenne,
  INCOMPLÈTE en ambre, « à venir », « absente » atténués), l'heure écoutée en CUE avec l'icône casque, la case cochée bordée CUE.
- **Champs numériques** des Paramètres sans flèches (↑ ↓ et la molette restent), l'unité écrite à droite (« ms », « dBFS », « Hz »).

Grilles de données : `Avalonia.Controls.DataGrid` 11.3.13 (MIT ; la série 11.3 de la grille s'arrête là, compatible avec Avalonia 11.3.22), utilisée par la médiathèque : colonnes en gabarits compilés, tri tenu par le ViewModel (la grille ne trie jamais elle-même, aucune réflexion), ordre et largeurs mémorisés. **TreeDataGrid écarté** : depuis 11.2 le
paquet n'annonce plus de licence MIT (intégré à l'offre commerciale Avalonia) ; les versions 11.0–11.1 ne déclarent aucune licence dans leur nuspec.
