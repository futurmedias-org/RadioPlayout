# ADR-0054 — Sobriété du serveur d'antenne : pas d'attente active, pas de GC forcé, une station vide ne tourne plus en boucle

[English](0054-sobriete-du-serveur-d-antenne.md) · **Français**

**Date** : 2026-11-05 · **Statut** : accepté · **Origine** : passe d'optimisation du serveur, mesures prises en production sur trois stations
(une à l'antenne avec Stereo Tool et deux sorties, deux vides) avant de changer quoi que ce soit.

## Contexte
Le serveur tenait sans peine (0,28 cœur, 750 Mo), la question n'était donc pas de le sauver mais de savoir où il dépensait pour rien. Mesures :
temps CPU de chaque thread sur 30 s (`/proc/1/task/*/stat`), une minute de journal général de MariaDB rangée par forme de requête, volume du
journal par message.

- `NullAudioOutput`, l'horloge logicielle : 75 % du CPU du processus, autant sur une station muette que sur la station à l'antenne. Elle dormait
  par tranches de 1 ms puis attendait activement la dernière milliseconde.
- `GC.GetTotalMemory(true)` toutes les 5 min, pour écrire une ligne de journal : une collection complète bloquante en boucle sur un serveur
  d'antenne, alors que la mesure ne sert qu'aux tests d'endurance.
- Une station sans musique : toutes les 15 s, un passage complet du catalogue (une vingtaine de requêtes) et une ligne d'incident. 13 585 des
  14 168 incidents en base au bout de deux jours étaient ce même message (déjà relevé par l'ADR-0047, 2 259 incidents).
- Le verrou d'antenne : trois requêtes par seconde et par station, dont une écriture (et un `fsync`), pour un bail de 10 s.
- La ligne d'état toutes les 5 s, plus une relecture des actions journalisée chaque minute : 46 Mo de journal par jour, soit à peine une journée
  d'historique avec la rotation par défaut de Kubernetes (5 fichiers de 10 Mo).

## Décisions

### Un seul sommeil par bloc, jamais d'attente active
`NullAudioOutput` dort une fois par bloc, jusqu'à l'échéance arrondie à la milliseconde inférieure. L'échéance est absolue : partir jusqu'à
1 ms en avance ne dérive pas, et le rendu ne prend jamais de retard de ce fait. Rien en aval ne dépend d'une précision sous la milliseconde : les
prises du bus ont plusieurs blocs de marge et les sorties passent par un retard commun de 2 s. **Écarté** : garder l'attente active pour les
tests. Une horloge qui se comporte autrement en test qu'en production ne teste plus la production.

### Un GC complet seulement quand on le demande
Sans `--gc-minutes`, la ligne « Memoire » donne le tas du dernier GC (`GC.GetGCMemoryInfo`) et ne déclenche rien. Avec `--gc-minutes`
(`tools/endurance.*`), la collection complète reste : c'est la seule mesure fiable d'une fuite. La ligne dit laquelle des deux elle donne.

### Une station vide attend, et le dit une fois
Quand la playlist est vide et que rien n'est tirable, les essais s'espacent en doublant (30 s, 60 s, puis 2 min au plus). Un incident au premier
échec, puis un rappel par heure. Une ligne qui arrive dans la playlist n'attend pas : elle est servie au tour suivant (1 s). De la musique
ajoutée à la médiathèque est trouvée au plus tard 2 min après. Le journal suit : une ligne « rien de tirable » quand les sources changent, sinon
une par heure. **Écarté** : ne plus rien tenter sur une station vide, car rien ne préviendrait du moment où elle cesse de l'être.

### Le bail s'écrit au tiers de sa durée, le verrou se relit toujours chaque seconde
La relecture fait le travail utile de l'arbitre (voir un studio prendre l'antenne, un bail perdu) et reste à 1 s. L'écriture passe à 3,3 s, et
devient une seule instruction sans lecture préalable : détenteur et jeton sont vérifiés par la base dans l'écriture même, ce qui rend inutile le
jeton de concurrence à cet endroit. Deux renouvellements peuvent se perdre avant l'expiration.

Conséquence assumée : après un arrêt **brutal**, le dernier signe de vie lu dans le bail est juste à 3,3 s près au lieu de 1 s, donc la reprise peut
rejouer jusqu'à 3,3 s du titre. L'arrêt propre, le cas courant, note l'instant exact sur la ligne et n'est pas concerné.

### La ligne d'état passe à une par minute
Chaque titre a déjà sa ligne « ON AIR », chaque changement d'état d'une sortie aussi, et le temps réel passe par l'API et `/metrics`. La relecture
des actions n'écrit plus que quand ses nombres changent.

## Ce qu'on n'a pas fait, et pourquoi
- **`ConnectionReset=false`** : la moitié des requêtes vues sont le `SET NAMES` qui suit la remise à zéro d'une connexion du pool. Mais MySqlConnector
  remplace alors cette remise à zéro par un ping (`ConnectionIdlePingTime`, 0 par défaut) : même aller-retour, et un état de session qui ne se
  remet plus à zéro. Rien à gagner.
- **`-filter_threads 1` sur FFmpeg** : 12 threads de moins, mais la mémoire propre d'un FFmpeg est de 10 Mo dans les deux cas. Les 52 Mo affichés sont
  surtout des bibliothèques partagées entre tous, et les threads en trop dorment.
- **Publication ReadyToRun** : le serveur est à l'antenne une seconde après son lancement ; rien à gagner pour une image plus lourde.
- **Index** : ceux que les requêtes réelles utilisent existent déjà.
- **Les relectures à 1 s du flux de secours** (playlist, sorties, verrou) : elles lui permettent de rester calé ; c'est sa fonction, sur une base
  occupée à 1 % d'un cœur. Les changer imposerait aussi de relancer le secours, donc de couper un instant les relais qu'il porte.
- **Les piges des stations vides** : 1,3 Go de silence par jour et par station. Elles relèvent de l'obligation de conservation, et une pige de silence
  est justement la preuve d'un silence : ne pas enregistrer selon ce qui passe serait une décision à prendre station par station. Une station qu'on
  n'exploite pas se désactive, et sa pige s'arrête avec elle.

## Conséquences
Le comportement à l'antenne ne change pas. Ce qui change pour l'exploitant : une station vide qu'on vient de remplir repart en 2 min au plus par la
seule médiathèque (toujours en 1 s par la playlist), et les incidents de cette station ne remplissent plus la page.
