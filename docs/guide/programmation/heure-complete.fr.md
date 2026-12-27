# Durée d'antenne et heure complète

[English](heure-complete.md) · **Français**

Une heure d'antenne fait **60:00, écrans compris**, à −5 s / +10 s. Pour y arriver, le générateur, le backtiming, le poste et le moteur
comptent le temps de la même façon : la **durée d'antenne effective** (`AirTime`) de chaque ligne.

## La durée d'antenne effective

Une ligne dure **de son début au départ du suivant** :

- le départ du suivant est l'**enchaînement** de la ligne, sinon sa fin, sinon la fin du fichier ; jamais de « point de mix par défaut à
  3 s de la fin » ;
- un suivant à heure fixe part à son heure (ancre comprise) ; un suivant à heure souple jamais avant la sienne ;
- une ligne « Commande » compte 0 ; une voix posée « pendant » un élément n'ajoute rien.

Un titre qui enchaîne 12 s avant sa fin compte donc 12 s de moins ; un titre sans enchaînement compte jusqu'au bout. C'est la même mesure
dans l'éditeur de mix, l'onglet HORLOGES, la colonne Fin de la playlist et le moteur.

## La cible : 60:00 à −5 s / +10 s

- Le générateur vise **de préférence un peu long** : un léger débordement est coupé en fondu par le top ; un trou appelle un bouche-trou.
- Loin de la fin, tirage normal ; près de la fin, chaque titre se choisit pour finir dans la fenêtre, **règles de rotation respectées
  d'abord** : un élément qui finit 0 à 10 s après la cible, sinon juste avant ; puis un titre qui laisse un reste finissable ; puis un
  élément plus court d'une autre source ; en dernier recours, en assouplissant (toujours écrit).
- La même mesure vaut pour toutes les cibles : « jusqu'à », prochain repère, fin de l'heure, en réservant la place des créneaux fixes qui
  suivent.
- Mesuré sur 4 horloges × 3 tirages × 96 heures : **toutes les heures dans la fenêtre** (moyenne +4 s), aucune règle assouplie.

## Écrans compris

- Une heure principale avec deux écrans de 1:35 et 1:20 fait **≈ 57:05 de principale + 2:55 d'écrans = 60:00**.
- Écrans intégrés par un créneau « Écran (liste séparée) » : leurs lignes sont des lignes de l'heure.
- Écrans insérés par leur événement : la principale **réserve leur place** (durée planifiée de l'écran, sinon sa cible), à l'endroit où
  l'action les placera. Une liste qu'aucun événement n'insère n'est pas réservée (« Écran non inséré »).
- Un écran vide ou absent à l'insertion laisse un trou, comblé par le bouche-trou et écrit au poste.

## Ce que voit le poste

- Colonne **Fin** de chaque ligne (départ + temps d'antenne). Un titre qui part à 01:52 et dure 7:54 affiche « fin 01:59:54 » : l'heure ne
  s'arrête pas à 52.
- Ligne **Fin de l'heure** sous la dernière ligne : « Fin de l'heure 01:59:54 · top 02:00:00 », puis « trou de 0:45 comblé par le
  bouche-trou » ou « déborde de 0:12, coupé en fondu » ; en ambre hors de la fenêtre.
- Résumé de l'heure du LOG : « n éléments · total 57:05 · écrans réservés 2:55 · heure 60:00 ».
- `program log RADIO <date> <heure>` écrit « … | +0:04 (ecrans compris : 02:55 reserves) | planifiee ».

## Heures déjà générées

Les heures en base **ne changent pas d'elles-mêmes** (jamais de programmation changée dans le dos de l'opérateur) : pour en profiter,
régénérer les heures futures non chargées avec `--keep-manual`. Voir [Générer et régénérer](generation.fr.md).

## Vérifié par un rejeu de l'antenne

`AirTimeSimulationTests` rejoue des heures générées avec le vrai moteur, les vrais players et le vrai bus, sur une horloge manuelle et sans
carte son (une heure en environ une seconde) : fin réelle = plan à 1 s près, chaque ligne à moins d'1 s de son heure, et sur **six heures
d'affilée** aucun trou de plus de 10 s avant un top ni aucun top retardé (+20 ms, un pas).

Décisions : [ADR-0011](../../adr/0011-programmation-musicale.fr.md) (compléments des 29 et 30 septembre), [ADR-0021](../../adr/0021-editeur-de-mix.fr.md).
