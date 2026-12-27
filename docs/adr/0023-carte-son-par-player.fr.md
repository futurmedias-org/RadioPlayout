# ADR-0023 — Deux players exclusifs, une carte son par player, barre de navigation

[English](0023-carte-son-par-player.md) · **Français**

**Date** : 2026-09-22 · **Statut** : accepté · **Demande** : l'exploitant, en regardant le logiciel relié au serveur d'essai

## Décision
- **Deux players, A et B**, comme une régie à deux voies : le deck C disparaît. Un poste en studio local crée exactement deux slots
  dans l'`AutomationEngine` quand une carte son est dédiée au player B (sinon trois, comportement historique), et le **slot i est le
  player i** : `AutomationSnapshot.SlotEntries` donne la ligne tenue par chaque slot, `LiveStationBinder` place les decks d'après ce
  tableau (repli par rôle courant / suivant en télécommande).
- **Une carte son par player** : `ClientConfig.AirB` (nullable) ; null = le player B sort sur le bus antenne comme le player A. Quand
  elle est définie, `App` ouvre un bus « AIR B » sur ce périphérique et passe `PlayerBuses = [AIR, AIR B]` au moteur local via
  `ClientSession`. Le changement se prend au prochain lancement (le nombre de slots se fixe au démarrage du moteur) ; Paramètres le dit.
  Rangée « PLAYER B » dans Paramètres › Audio avec l'option « Comme le player A ».
- **Exclusivité manuelle A/B** : PLAY sur un deck est refusé (bouton inactif, texte « Attend la fin du deck A » en ambre, message dans
  la barre d'antenne) tant que l'autre deck tient l'antenne. L'automation (PLAY NEXT, segue au point de mix, heures fixes) n'est pas
  concernée : elle enchaîne toujours d'un player à l'autre.
- **Barre de navigation en haut** : Programmation, Médiathèque, Cue, Voice track, Mix à gauche ; Paramètres, thème, aide à droite.
  La barre du bas ne garde que l'antenne (PLAY NEXT / FADE / STOP), la dernière information et les modes ; la barre de la playlist
  ne garde que les actions sur la ligne (ON, PFL, jouer ensuite, recycler, retirer).

## Écarté
- Un routage par player côté serveur : le serveur n'a qu'une sortie (encodeurs, logger) ; la carte par player n'a de sens qu'au studio.
- Interdire aussi l'enchaînement automatique : ce serait casser le segue ; la demande porte sur le lancement manuel.
- Bascule à chaud du bus du player B : demanderait de recréer les players du moteur pendant l'antenne ; refusé, redémarrage explicite.
