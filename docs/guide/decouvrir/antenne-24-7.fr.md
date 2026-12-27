# L'antenne 24/7 : le serveur tient, le poste pilote

[English](antenne-24-7.md) · **Français**

Le serveur est toujours là : il joue l'antenne par défaut, reprend la main si un studio disparaît, et continue même sans sa base de
données. Le poste choisit à la connexion s'il télécommande le serveur ou s'il joue lui-même.

## Deux façons de travailler au poste

| | Télécommande | Studio local |
|---|---|---|
| Qui joue | le serveur | le poste, sur sa carte son |
| Qui diffuse (encodeurs) | le serveur | le serveur reste en veille chaude ; les encodeurs envoient du silence au rythme réel, le montage Icecast reste ouvert |
| Ce que fait le poste | il envoie des commandes et affiche l'état poussé par le serveur | il fait tourner l'automation partagée sur son moteur local |
| Si le poste disparaît | rien ne change, l'antenne continue | le serveur reprend l'antenne à l'heure courante après le bail (5 s) |
| Usage | régie standard, poste de programmation | studio qui veut sa propre carte son (fader, latence courte) |

Le choix se fait sur l'écran de connexion (« Télécommande : le serveur joue l'antenne ; ce poste la pilote » / « Studio local : ce poste
joue l'antenne sur sa carte son »).

## Le verrou d'antenne

Une seule source tient l'antenne à la fois. Le verrou est une ligne par station en base, avec un **bail** renouvelé par battement de cœur.

- **Le serveur est le détenteur par défaut** : un studio lui prend l'antenne sans formalité, le serveur passe en veille chaude avec un fondu.
- **Prendre l'antenne à un autre studio** exige la prise forcée (droit `antenne.forcer`, tracée en incident).
- **Sans battement pendant 5 s**, le serveur reprend l'antenne à l'heure courante avec un fondu d'entrée (mesuré : 1,2 s après la
  disparition du client dans le test de résilience, bail réduit à 1 s).
- Les autres postes voient qui tient l'antenne (« STUDIO … (lecture seule) ») ; leurs commandes d'antenne sont désactivées, mais ils peuvent
  encore éditer la playlist (insérer, retirer, déplacer, recycler).

## Ce qui tient l'antenne debout

| Panne | Comportement |
|---|---|
| **Base de données perdue** | L'antenne continue : la playlist est en mémoire, les écritures (playlist, historique, incidents) sont mises en file et rejouées au retour de la base. Le verrou n'est jamais relâché. |
| **Serveur redémarré** (watchdog, mise à jour, crash) | Docker ou Kubernetes le relance en quelques secondes ; il reprend **à l'heure courante** : ce qui aurait dû passer est sauté, l'élément théoriquement à l'antenne repart à sa position.  |
| **Studio disparu** | Reprise par le serveur après le bail. Si le studio revient, il apprend au battement suivant qu'il a perdu la main et coupe son son local. |
| **Fichier manquant ou corrompu** | Sauté avec un incident ; l'autre player n'est pas touché (FFmpeg tourne dans un processus à part). |
| **Silence d'antenne** (AUTO, serveur) | Après 10 s sous −50 dBFS : déclencheur « Silence » des actions, puis élément suivant, puis remplissage de secours, palier toutes les 15 s. |
| **Programmation qui s'arrête** | Génération automatique chaque nuit jusqu'à J+14 ; incident au poste si l'horizon passe sous 7 jours. |
| **Lien réseau du studio local coupé** | Le poste continue sur son cache, met son historique de diffusion en file et le pousse au retour du lien. |

Ces scénarios sont rejoués par les tests d'intégration (vrai moteur audio, vrais fichiers, panne de base injectée) : voir
[Développement](../../developpement.fr.md).

## Une heure qui tient à la seconde

Le serveur garde aussi la forme de l'heure :

- **le top part à 00:00** (±20 ms mesurés), préchargé 30 s avant, le titre en cours en fondu ([Heures fixes](../programmation/heures-fixes.fr.md)) ;
- **un trou avant le top est comblé par un bouche-trou** musical ([Bouche-trou et secours](../programmation/bouche-trou-secours.fr.md)) ;
- **l'heure générée fait 60:00 écrans compris**, à −5 s / +10 s ([Durée d'antenne et heure complète](../programmation/heure-complete.fr.md)).

Décisions : [ADR-0008](../../adr/0008-automation-partagee-et-verrou-antenne.fr.md), [ADR-0015](../../adr/0015-securite-antenne-logger-reporting.fr.md).
