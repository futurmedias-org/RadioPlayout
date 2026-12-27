# Les modes AUTO, ASSIST et LIVE

[English](modes-antenne.md) · **Français**

Le mode dit qui décide du prochain départ : l'automation (AUTO), l'animateur sur une playlist préparée (ASSIST) ou l'animateur seul
(LIVE). On change de mode à chaud, sans coupure, avec Ctrl+1, Ctrl+2 et Ctrl+3.

## Les trois modes

| Mode | Touche | Ce qui se passe |
|---|---|---|
| **AUTO** | Ctrl+1 | L'automation enchaîne seule au point d'enchaînement, à l'échantillon près. Heures fixes, bouche-trou et reprise de secours sont actifs. **Le transport est verrouillé** : PLAY NEXT, FADE, STOP et ON ne font rien. |
| **ASSIST** | Ctrl+2 | L'automation charge le suivant ; l'animateur le lance (PLAY NEXT, Espace). Rien ne repart tout seul après un STOP. |
| **LIVE** | Ctrl+3 | Rien ne part tout seul. L'animateur lance chaque élément. |

> [!WARNING]
> **En AUTO, on ne peut pas couper l'antenne par erreur.** PLAY NEXT, FADE, STOP, ON et le transport des decks A / B sont désactivés,
> leurs touches ne font rien, la console les ignore et le serveur les refuse. Pour agir, passer d'abord en ASSIST (Ctrl+2) ou LIVE
> (Ctrl+3). Détail : [Le verrou de transport en AUTO](../antenne/verrou-auto.fr.md).

## Ce qui reste automatique dans chaque mode

| Mécanisme | AUTO | ASSIST | LIVE |
|---|---|---|---|
| Enchaînement au point de mix | oui | non (le suivant attend) | non |
| Barrière d'heure fixe (rien de l'heure suivante avant le top) | oui | non : PLAY NEXT reste libre et prime | non : PLAY NEXT reste libre et prime |
| Bouche-trou avant une heure fixe | oui (serveur) | non | non |
| Reprise de secours après 10 s de silence | oui (serveur) | incident seulement | incident seulement |
| Actions programmées (événements) | oui | oui | oui |
| Chargement de l'heure suivante vers H:45 | oui | oui | oui |

La sécurité d'antenne n'agit **jamais** en ASSIST ni en LIVE : l'animateur peut vouloir un silence. Elle écrit un incident et l'alerte
SILENCE s'affiche.

## Quel mode pour quoi

- **AUTO** : la nuit, le week-end, toute tranche sans animateur. C'est le mode par défaut du serveur.
- **ASSIST** : une émission animée sur une playlist préparée ; l'animateur garde la main sur chaque départ.
- **LIVE** : une émission libre, un direct, une interview ; l'animateur joue ce qu'il veut, quand il veut.

## Pause

La pause (bouton PAUSE / REPRENDRE sur le deck à l'antenne) gèle la lecture à l'échantillon. Elle n'est possible qu'en ASSIST ou LIVE.
Une antenne mise en pause en ASSIST puis passée en AUTO reste en pause : repasser en ASSIST pour la reprendre.

Décisions : [ADR-0008](../../adr/0008-automation-partagee-et-verrou-antenne.fr.md) (automation partagée et verrou),
[ADR-0015](../../adr/0015-securite-antenne-logger-reporting.fr.md) (sécurité d'antenne).
