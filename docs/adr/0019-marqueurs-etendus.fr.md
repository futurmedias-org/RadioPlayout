# ADR-0019 — Marqueurs étendus : intro 2/3, hook, boucle, ancre (contrat 1.1)

[English](0019-marqueurs-etendus.md) · **Français**

**Date** : 2026-09-21 · **Statut** : accepté

## Décision
- Les huit nouveaux marqueurs (`Intro2Ms`, `Intro3Ms`, `HookInMs`, `HookFadeMs`, `HookOutMs`, `LoopInMs`, `LoopOutMs`, `AnchorMs`) sont ajoutés **en paramètres optionnels de fin** de `CuePointsDto` et `ManualCuesDto`. Le contrat passe en **1.1** (mineur) : un client 1.0 continue de fonctionner, il ignore simplement les champs.
- Même modèle que les marqueurs existants : colonne manuelle nullable par marqueur (null = automatique), l'analyse ne propose que le **hook** (`AutoHookInMs/AutoHookOutMs` : fenêtre de 10 s la plus énergique hors intro et outro, alignée sur la seconde). Intro 2/3, boucle et ancre sont toujours saisis à la main. Migration `CuesExtended`.
- **Boucle** : effective seulement pour les éléments de type *Bed* ; le décodeur revient à `LoopIn` en atteignant `LoopOut` (thread de décodage, zéro allocation sur le thread audio) ; l'élément n'a plus de fin ni de segue automatique, c'est l'opérateur ou une heure fixe qui enchaîne.
- **Ancre** : pour une heure fixe, l'élément démarre à `FixedTimeUtc − (Anchor − CueIn)` pour que l'ancre tombe pile sur l'heure (`PlaylistEntry.HardStartUtc`). Le backtiming, l'auto-float et le déclenchement utilisent tous cet instant.
- **Deck** : le compte à rebours d'intro vise le prochain point (INTRO 1, 2, 3) et s'éteint après le dernier.
- Éditeur : une **liste ligne par ligne** de tous les marqueurs (valeur, origine, ◀ ▶ ±100 ms, POSER, AUTO/EFFACER, TEST) à droite de la forme d'onde, en plus des cinq boutons historiques. Hook et boucle vont par paire (poser l'un crée l'autre, effacer l'un efface les deux).

## Écarté
- Une table de marqueurs libres (nom + position) : plus souple mais l'automation, le backtiming et le deck ont besoin de sémantique fixe. Les huit marqueurs couvrent l'usage mAirList.
- Boucle rendue côté thread audio (ring rembobiné) : plus complexe pour le même résultat ; le décodeur a déjà `Seek`.
