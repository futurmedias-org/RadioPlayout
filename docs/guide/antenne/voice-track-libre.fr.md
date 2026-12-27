# Voice track avant, après, pendant

[English](voice-track-libre.md) · **Français**

Une voix se pose où l'on veut : **avant**, **après** ou **pendant** un élément,
dans la playlist d'antenne comme dans une heure planifiée de la Programmation, avec la baisse du son en dessous.

> [!NOTE]
> Demande à l'origine : « que les gens puissent faire du voicetrack libre dans la programmation, ils rajoutent ce qu'ils veulent avant,
> après ou pendant avec une gestion du son ».

## Où

Clic droit sur un élément :

- dans la **playlist d'antenne** (élément en attente) ;
- dans la **Programmation**, onglet LOG (heure planifiée, **pas encore chargée** ; jamais sur une ligne d'écran pub).

Menus : **Voice track avant…**, **Voice track après…**, **Voice track pendant…**, et toujours « Voice track entre cet élément et le
suivant » (Ctrl+T). Droit `voix.enregistrer`.

## Avant et après : une ligne de plus

La voix devient une **ligne** du log ou de la playlist, posée par la fenêtre de [voice tracking](voice-tracking.fr.md) sur un seul élément
(« VT : avant B » / « VT : après A »). Une voix avant la première ligne d'une heure reprend son heure fixe : la voix part au top, la
ligne enchaîne sous elle.

Le bouton **Son · dessous −12 dB**, à côté de Valider, règle :

| Réglage | Défaut | Plage |
|---|---|---|
| Gain de la voix | 0 dB | −12 à +12 dB |
| Baisse de ce qui joue sous la voix | −12 dB | 0 à −30 dB (0 = pas de baisse) |
| Descente avant la voix | 0,4 s | 0 à 5 s |
| Remontée après la voix | 0,8 s | 0 à 5 s |

Une ligne VT avec baisse porte la puce « dessous −12 dB ».

## Pendant : une voix posée sur l'élément

**Voice track pendant…** ouvre une fenêtre dédiée : l'élément et la voix sur la même ligne de temps.

- La musique est dessinée plus bas là où elle baisse, rampes tracées.
- La voix se glisse à la souris ou se cale avec ← / → (0,1 s ; Maj 1 s ; Ctrl 0,01 s).
- Réglages : baisse de l'élément, descente, remontée, gain de la voix.
- **Pendant la prise, l'élément joue au casque et baisse dès que le micro s'ouvre** : on entend ce qu'entendront les auditeurs. La
  réécoute rejoue le résultat avec la même baisse.
- **Importer un fichier…** (Ctrl+I, WAV) remplace la prise.
- Touches : Espace (étape suivante), P (écouter l'élément 5 s avant la voix), M (micro), F12 (stop), Retour arrière (nouvelle prise),
  Ctrl+S (poser la voix), Échap (abandonner).

Sous la ligne hôte, le badge **« 🎙 voix 0:12 à 1:30 · −12 dB »** ; « Modifier… » rouvre la fenêtre, « Retirer… » la supprime après
confirmation.

## À l'antenne

- Le serveur démarre la voix **à l'échantillon près** au milieu de l'élément et le baisse en douceur ; une voix posée **n'ajoute aucune
  durée** à l'heure.
- Si l'élément est sauté, arrêté, fondu, coupé par une heure fixe ou remplacé par PLAY NEXT, une voix qui parle s'arrête en 300 ms et le
  son revient ; une voix pas encore partie ne part plus.
- **Voix plus longue que ce qui reste de l'élément** : elle continue seule et le suivant n'est **pas** baissé ; la fenêtre l'annonce.
- Fichier de voix manquant : incident, l'élément passe sans baisse.
- Une voix posée se modifie tant qu'elle n'est pas partie ; une voix qui parle ne se déplace plus, elle se retire.
- L'historique de diffusion écrit la voix comme une ligne Voice track rattachée à son élément ; elle ne change ni le titre envoyé aux
  encodeurs ni les déclencheurs « début d'élément ».

## Limites

- Une seule voix « pendant » par élément (deux voix sur un titre : l'une avant ou après).
- Une heure déjà chargée ne se modifie plus dans la Programmation : la voix se pose alors dans la playlist d'antenne.
- Un poste plus ancien fonctionne avec ce serveur mais ne voit pas les voix posées « pendant » (et, en studio local, ne les joue pas).
- L'export / import XML et M3U d'une heure ne transporte pas encore les voix.
- Un élément recyclé repart sans sa voix posée (elle est propre à une diffusion).

Décision : [ADR-0014](../../adr/0014-voice-tracking.fr.md), complément « voice track libre ».
