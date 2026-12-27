# Les piges

[English](piges.md) · **Français**

Le serveur enregistre l'antenne heure par heure ; le poste liste ces piges et les télécharge, sans partage réseau à monter. La rétention
(30 jours par défaut, le minimum légal en France) et la qualité (128 kb/s par défaut) se règlent depuis le poste.

## Ouvrir

**Piges** dans le rail, ou **Ctrl+G**. Voir la liste, écouter, télécharger et régler la rétention sont quatre droits distincts (`piges.voir`, `piges.ecouter`,
`piges.telecharger`, `piges.regler`).

## L'écran

- **État** : puce « EN COURS : 24/09 10h, 12,4 Mo » (pastille rouge qui pulse) ou « ARRÊTÉ ».
- **Journées** à gauche (nombre d'heures, poids), **grille des 24 heures** à droite : taille écrite, **à venir** pour les heures futures,
  **absente** pour une heure passée sans fichier, **INCOMPLÈTE** en ambre (serveur relancé en cours d'heure), case à cocher.
  Les 24 heures tiennent à 1280 × 720.
- Résumé : « 4 heures enregistrées · 41,6 Mo · 7 absentes · 13 à venir ».
- **Télécharger la journée** sur la journée affichée ; **Tout cocher · Décocher · Télécharger (3)** dans la barre des heures cochées,
  avec « 3 heures cochées · 165,0 Mo ».
- **Bande des téléchargements** : EN ATTENTE / 43 % / TERMINÉ / DÉJÀ LÀ / ERREUR, deux à la fois, un fichier interrompu reprend où il en
  était ; **Ouvrir le dossier** (dernier dossier retenu par le poste).
- **Rétention et qualité ▸** (replié) : jours de rétention, débit, estimation « 128 kb/s ≈ 58 Mo par heure · 41 Go pour 30 jours »,
  occupation du disque ; modifiable avec le droit `piges.regler`.

L'heure **en cours** d'enregistrement n'est pas téléchargeable : elle le devient à la prochaine heure ronde. Les fichiers s'appellent
`RADIO_2026-09-23_21h.mp3`. L'écran se rafraîchit toutes les 60 s.

| Touche | Effet |
|---|---|
| Ctrl+Maj+S | Télécharger les heures cochées |
| Ctrl+A | Cocher toutes les heures de la journée |
| Ctrl+O | Ouvrir le dossier des téléchargements |
| F5 | Actualiser |

## Qualité et encombrement

Le débit vaut pour le **fichier suivant** (prochaine heure ronde) ; l'heure en cours garde le sien et rien n'est réencodé. La rétention
est lue par la purge suivante, jamais en cours d'heure : une saisie trop courte se corrige avant d'effacer quoi que ce soit.

| Qualité | Une heure | 30 jours |
|---|---|---|
| 64 kb/s (voix) | ≈ 29 Mo | ≈ 21 Go |
| 128 kb/s (recommandé) | ≈ 58 Mo | ≈ 41 Go |
| 192 kb/s (haute qualité) | ≈ 86 Mo | ≈ 62 Go |
| 320 kb/s (maximum) | ≈ 144 Mo | ≈ 104 Go |

Choix possibles : 64, 96, 128, 160, 192, 256 ou 320 kb/s ; rétention de 1 à 365 jours. Téléchargements et changements de réglage sont
tracés dans l'audit.

## Côté serveur

Un MP3 par heure locale sous `<racine>/<STATION>/<aaaa-MM-jj>/<HH>.mp3` (`RADIO_LOGGER_ROOT`, par défaut
`/var/lib/radio-server/logger`), rotation sans perte à la frontière de l'heure, purge par jour, enregistrement suspendu avec incident si
le disque passe sous 2 Go libres. Voir [Historique de diffusion et relevés de droits](../../reporting.fr.md).

Décision : [ADR-0015](../../adr/0015-securite-antenne-logger-reporting.fr.md), complément « piges téléchargeables ».
