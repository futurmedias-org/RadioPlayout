# Le moteur d'automation

[English](automation.md) · **Français**

`Radio.Automation` décide de ce qui part et quand : playlist, backtiming, modes, heures fixes, bouche-trou, reprise, cartwall, actions,
voice tracking. Le serveur (`StationPlayoutService`) et le poste en studio local (`ClientSession`) l'utilisent tel quel.

## Les briques

| Brique | Rôle |
|---|---|
| `Playlist` | Insertion, PLAY NEXT, retrait, déplacement (jamais devant l'élément en cours), recyclage, insertion d'une heure à sa place, voice tracks. |
| `AutomationEngine` | AUTO enchaîne à l'enchaînement, ASSIST charge et attend, LIVE ne fait rien ; heures fixes ; fichier manquant sauté avec incident ; reprise à l'heure courante ; voix posées et baisse. |
| `Backtiming` | Heures projetées, conflits annoncés (coupure, trou, élément qui ne démarrera pas avant l'heure fixe). L'ordre de la playlist fait foi. |
| `AirTime` | La mesure commune de la durée d'antenne d'une ligne (du début au départ du suivant). |
| `PlaylistRetention` | Garde l'heure locale en cours (40 lignes jouées au plus). |
| `AutoTransportLock` | Refuse les gestes de transport en AUTO. |
| `ActionEngine` | Événements et déclencheurs, listes d'actions. |
| `CartwallEngine` | Un player préchargé par case. |
| `VoiceTrackPlanner`, `VoiceTrackSession` | Plan d'un voice track, machine à états de la prise. |
| `Remote` | GPIO série, console DHD RM2200D. |

## Le cycle d'une ligne

1. **En attente** dans la playlist.
2. **Préchargée** dans un player quelques éléments avant l'antenne (6 s d'audio décodé d'avance) ; une heure fixe est préchargée au plus
   tard 30 s avant ; les extraits à venir sont montés à ce moment.
3. **À l'antenne** : départ à l'enchaînement du précédent (armé dans le player, à l'échantillon), à son heure fixe, ou par un geste.
4. **Jouée**, **sautée** (note « sauté : heure fixe 21:00 »), ou **en erreur** ; écrite dans l'historique de diffusion.
5. **Purgée** au passage de l'heure suivante.

Chaque ligne porte son **origine** : log, insertion à la main, bouche-trou, autre (contrat 1.4). Les insertions à la main survivent au
passage d'une heure fixe.

## Les règles d'heure fixe

- La première heure fixe en attente est une **barrière** : seul ce qui la précède est préchargé ; rien ne la dépasse en AUTO.
- Trou d'au moins 3 s prévu dans moins de 30 s : le moteur demande un **bouche-trou** (`GapFiller`), inséré juste avant elle, coupé en fondu.
- À l'heure : ce qui joue part en fondu, ce qui attend devant est sauté (sauf insertions à la main et heures imposées plus tardives).
- Sans player libre, le player préchargé le plus lointain est libéré (`ReclaimFor`), jamais celui d'une heure fixe ni un player armé à
  moins de 300 ms de son enchaînement.

Voir [Heures fixes et top à 00:00](../programmation/heures-fixes.fr.md).

## Le serveur autour du moteur

| Service | Rôle |
|---|---|
| `AirLockService` | Verrou d'antenne par station (ligne en base, bail, jeton de concurrence). |
| `StationPlayoutService` | L'arbitre : à l'antenne, veille chaude, reprise en moins de bail + 1 s ; backend des commandes de l'API ; purge chaque minute. |
| `PlaylistStore`, `DurableWriter` | Persistance différentielle de la playlist ; playlist, historique et incidents écrits en différé, rejoués au retour de la base. |
| `LogLoader` | Charge l'heure suivante 15 min avant son début (et à la demande) ; marque la base avant d'écrire en playlist. |
| `AirSafetyMonitor` | Silence → déclencheur, élément suivant, secours, paliers de 15 s ; AUTO serveur seulement. |
| `AirFillService` | Sources et tirage des bouche-trous et du secours. |
| `StationActionsRunner` | Événements et liaisons rechargés toutes les 60 s. |
| `AutoGenerationService` | Génération nocturne de toutes les listes jusqu'à J+14. |
| `StationEncoderRunner` | Encodeurs sur la prise du bus antenne, titres au départ de chaque élément. |

## Le poste autour du moteur

`ClientSession` (télécommande ou studio local, battement de cœur, reconnexion, une antenne par session, fermeture refusée tant que le poste
tient l'antenne), `LocalMediaCache` (copie des prochains éléments), `OfflineAsRunQueue` (historique poussé au retour du lien),
`LiveStationBinder` (état du serveur projeté sur la fenêtre, lignes réconciliées par identifiant), `IAirController` (commandes par l'API ou
moteur local).

## Tester sans attendre

`AirSimulation` (tests) rejoue l'antenne avec le vrai moteur, les vrais players et le vrai bus, sur une horloge manuelle et sans carte son :
une heure en environ une seconde. Un défaut d'enchaînement ou d'heure fixe se reproduit ainsi en test avant d'être corrigé.

Décisions : [ADR-0008](../../adr/0008-automation-partagee-et-verrou-antenne.fr.md), [ADR-0011](../../adr/0011-programmation-musicale.fr.md),
[ADR-0012](../../adr/0012-evenements-et-actions.fr.md), [ADR-0015](../../adr/0015-securite-antenne-logger-reporting.fr.md).
