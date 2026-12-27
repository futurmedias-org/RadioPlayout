# ADR-0005 — La sortie logicielle est une sortie de production, pas un bouchon de test

[English](0005-sortie-logicielle-horloge-serveur.md) · **Français**

**Statut** : accepté (2026-09-20)

**Contexte** : le serveur nominal (VPS) n'a pas de carte son ; il doit pourtant cadencer l'antenne
et alimenter les encodeurs. Le client doit aussi pouvoir tourner « sans aucune carte son physique ».

**Décision** : `NullAudioBackend` cadence le bus avec une horloge `Stopwatch` (attente hybride
sommeil + spin, `timeBeginPeriod(1)` sur Windows), livre chaque bloc via `Tap` (futur
`Radio.Server.Encoders`), et est traité comme n'importe quel autre backend : mêmes tests, mêmes
statistiques, même repli. Une sortie ALSA/PipeWire viendra en plus, pas à la place.

**Conséquence** : la dérive de l'horloge logicielle par rapport au temps réel doit rester nulle en
moyenne (rattrapage borné à 4 périodes pour ne pas rafaler après une pause de debug). Elle sera
mesurée dans le test d'endurance serveur du jalon 8.
