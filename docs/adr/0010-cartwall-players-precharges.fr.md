# ADR-0010 — Cartwall : un player préchargé par cellule, disposition versionnée par station

[English](0010-cartwall-players-precharges.md) · **Français**

**Statut** : accepté (2026-09-21)

**Décisions** :
- **Un player dédié par cellule de la page active**, chargé dès l'affichage (état `Ready`) : le déclenchement
  n'ouvre aucun fichier, il envoie une commande au thread audio et le son sort au bloc suivant. Mesuré :
  24 cellules préchargées, 300 déclenchements, 9,75 ms au p99 entre la commande et la première frame rendue,
  soit 19,8 ms estimés jusqu'au DAC avec un tampon de 10 ms (objectif < 50 ms). Coût : 6 s de ring par cellule
  (≈ 2,3 Mo), négligeable ; le bus cartwall est créé avec `MaxPlayersPerBus` ≥ capacité de la page.
- Après lecture (fin naturelle, arrêt ou fondu), la cellule est **rechargée automatiquement** : le prochain appui
  est aussi immédiat que le premier. Changer d'onglet recharge les slots libres mais n'arrête jamais un jingle
  en cours.
- **Solo** : lancer une cellule fond les autres (fondu propre à chaque cellule, 500 ms par défaut, 0 = coupe
  sèche). **Mix** : superposition. Appuyer sur une cellule qui joue l'arrête avec son fondu.
- Le cartwall a **son propre bus** (sortie configurable : ON AIR, ou une sortie dédiée console), distinct du bus
  d'automation et du bus PFL.
- La disposition (`CartwallLayout` : pages, grille jusqu'à 12×12, cellules avec libellé, couleur, fichier,
  cues, fondu, boucle) est un document JSON versionné, **stocké par station en base** (`CartwallLayouts`) et mis
  en cache localement en JSON (`JsonFileCartwallStore`) pour tenir hors ligne. Raccourcis standard : F1–F12 puis
  Maj+F1–F12 pour les 24 premières cellules de la page active.
- L'édition (libellé, couleur, fichier, fondu, boucle, grille, pages) se fait dans un mode **ÉDITER** explicite :
  hors de ce mode, un appui joue, jamais autre chose. Aucun menu contextuel, aucun double-clic.

**Alternatives écartées** : un pool de quelques players partagés chargés à l'appui (50 à 200 ms d'ouverture
FFmpeg par appui, inacceptable pour un jingle) ; disposition dans un fichier local seulement (les studios
d'une même antenne doivent voir le même cartwall) ; cellules jouées sur le bus d'automation (un jingle
lancé pendant un segue serait fondu avec le titre par l'automation).
