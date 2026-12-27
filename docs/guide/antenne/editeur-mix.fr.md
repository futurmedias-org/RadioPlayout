# L'éditeur de mix

[English](editeur-mix.md) · **Français**

L'éditeur de mix règle la transition entre deux lignes consécutives de la playlist, en voyant les deux formes d'onde et en écoutant
l'enchaînement exactement comme l'antenne le jouera. Le réglage vaut pour cette diffusion ; il s'applique même à chaud sur la ligne à
l'antenne. Il s'ouvre par **Mix** (rangée d'actions, clic droit) ou **Ctrl+Maj+X**.

## La fenêtre

- **Deux formes d'onde** alignées sur le départ du suivant : le précédent en haut, le suivant en bas, une règle en secondes autour du
  départ, la zone de chevauchement teintée, les rampes de fondu dessinées.
- **Cinq poignées**, glissables (prise de 12 px de part et d'autre du trait, allumée au survol) ou au clavier : **1 · Enchaînement**, **2 · Fin du précédent**, **3 · Fondu de sortie**, **4 · Début du
  suivant**, **5 · Fondu d'entrée**. Résumé : « Chevauchement 2,8 s » ou « Enchaînement sec ». Valeurs au centième (« 3:02.00 »).
- **Vumètre de pré-écoute** à gauche des poignées : les deux titres additionnés, ce qui fait voir l'écrêtage pendant le chevauchement.

## Écouter et appliquer

| Action | Touche | Effet |
|---|---|---|
| **Écouter la transition** | Espace, P | 10 s avant le départ du suivant, les deux fichiers enchaînés au casque, le suivant armé sur l'enchaînement à l'échantillon près. L'écoute s'arrête seule 15 s après le départ du suivant. |
| **▶ Depuis l'enchaînement** | Maj+P | Part du point de mix lui-même : le précédent reprend à l'enchaînement avec son fondu de sortie, le suivant démarre aussitôt. Même arrêt automatique. |
| **Enchaînement ici** | S | Pose l'enchaînement à la tête de lecture : le suivant part là. |
| Choisir une poignée | 1 à 5 | |
| Caler la poignée | ← / → | ±100 ms (Maj : ±1 s ; Ctrl : ±10 ms) |
| **Appliquer à cette transition** | Ctrl+S | Le seul vert. Marqueurs des deux lignes mis à jour. |
| Appliquer et fermer | Entrée | |
| Revenir à l'origine | Ctrl+Z | Les valeurs de la ligne avant édition. |
| Zoom | + / − / 0 | 0 recadre sur la transition (30 s de chaque côté). |
| Fermer | Échap | Confirmation si la transition n'est pas appliquée ; le son s'arrête toujours. |

- **Ligne préchargée** : rechargée avec les nouveaux marqueurs. **Ligne à l'antenne** : enchaînement et fondu de sortie déplacés **à
  chaud** dans le player, sans coupure.
- **Enregistrer dans les deux titres…** (confirmé) écrit en plus les marqueurs manuels des deux médias : ils vaudront pour les heures
  générées ensuite. « Valeurs des titres » recharge les valeurs des médias.
- Le « départ du suivant » réglé ici est la mesure commune du générateur, du backtiming et du moteur : déplacer l'enchaînement change tout
  de suite le temps d'antenne de la ligne dans la playlist (heures projetées, écart au point fixe).

Décision : [ADR-0021](../../adr/0021-editeur-de-mix.fr.md).
