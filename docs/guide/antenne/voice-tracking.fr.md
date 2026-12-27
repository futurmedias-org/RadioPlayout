# Voice tracking entre deux éléments

[English](voice-tracking.md) · **Français**

Le voice tracking enregistre la voix de l'animateur entre deux éléments, en écoutant la fin du précédent et le début du suivant comme à
l'antenne. Tout se pilote à la barre d'espace, en quatre étapes. La prise devient un élément de playlist ordinaire.

## Ouvrir

- **Ctrl+T** sur l'élément sélectionné (A) : voix **entre A et B** si un suivant est en attente, voix **après A** sinon.
- **Clic droit › Voice track avant… / après…** : voix calée sur un seul élément. **Voice track pendant…** pose une voix par-dessus un
  élément : voir [Voice track avant, après, pendant](voice-track-libre.fr.md).

## Les quatre étapes (Espace)

Le bandeau du haut écrit « 1 DÉPART · 2 PARLER · 3 LANCER · 4 STOP · ÉCOUTER · VALIDER » ; une phrase dessous dit toujours ce que fera la
prochaine touche.

| Étape | Touche | Ce qui se passe | Compteur |
|---|---|---|---|
| 1. **DÉPART** | Espace (ou P) | La fin de A joue au casque depuis 8 s avant son enchaînement. | « fin de A dans 8.0 » |
| 2. **PARLER** | Espace (ou M) | Le micro s'ouvre, la musique baisse ; la piste « Voix » se dessine en direct. | « voix 0:03 » |
| 3. **LANCER** | Espace | B part sous la voix. | « intro restante 0:12 », ambre sous 3 s, rouge avec « vous parlez sur le chant » |
| 4. **STOP** | Espace (ou F12) | Fin de la prise. La même image devient le résultat. | « prise » |

M ouvre directement le micro, sans écouter A. Dans le cas « après A », il n'y a pas d'étape LANCER : la prise s'arrête au STOP et le VT
enchaîne à sa fin. Dans le cas « avant B », il n'y a pas d'écoute : la prise démarre à PARLER et Espace lance B.

## La ligne de temps

Un axe en secondes (0 = l'enchaînement de A) et trois pistes, une seule tête de lecture :

- **A — fin** : la vraie forme d'onde du précédent, marqueurs « enchaînement » et « fin », dessinée plus bas et éteinte là où elle baisse
  sous la voix ;
- **VOIX** : la prise, construite en direct à partir des crêtes réelles du micro (silences du gate éteints), recalculée depuis le fichier
  WAV après le STOP ;
- **B — intro** : le suivant depuis son début, marqueur « fin d'intro », en fantôme tant qu'il n'est pas lancé.

Le micro a son vumètre à trois zones écrites (trop bas · bon · trop fort) et deux puces : « Silence / Voix détectée » (le gate) et
« Compression −1,8 dB ».

## Caler, réécouter, valider

- **Glisser** la voix (par rapport à A) ou le départ de B (dans la voix) à la souris ; ou choisir la poignée (**1** la voix, **2** le
  départ de B) et la caler avec ← / → (0,1 s ; Maj 1 s ; Ctrl 0,01 s). Un déplacement refusé est expliqué en une phrase.
- **◁ Réécouter** (Espace) : le résultat comme à l'antenne, depuis 3 s avant la voix (trois players chaînés au casque).
- **↺ Nouvelle prise** (Retour arrière), **✓ Valider** (Ctrl+S : insère dans la playlist et ferme), **Annuler** (Échap ; confirmation
  seulement si une prise serait perdue).
- **Son · dessous −12 dB** : gain de la voix et baisse de ce qui joue sous elle (voir [voice track libre](voice-track-libre.fr.md)).

L'état est écrit dans l'en-tête : PRÊT, ÉCOUTE, ENREGISTREMENT, TERMINÉ, ANNULÉ, avec sa phrase.

## Ce que devient la prise

- Un **élément de playlist ordinaire** (nature Voice track, fichier WAV 24 bits) : début et fin rognés des silences, **enchaînement = l'instant
  où B démarre** (talk-over sur l'intro). L'automation rejoue exactement ce que l'animateur a entendu.
- Les marqueurs **de cette diffusion** de A sont révisés (enchaînement avancé au début de la voix, fondu de 2 s si la voix coupe la fin) ;
  le titre A en médiathèque n'est pas modifié.
- Côté serveur, le WAV devient un élément de la station (dossier `voicetracks/<station>/<aaaa>/<mm>/`), l'auteur dans le commentaire. Les
  voice tracks non utilisés de plus de 30 jours sont purgés une fois par jour.
- Chaîne micro : coupe-bas 80 Hz, gate, compresseur léger, limiteur ; réglable dans Paramètres › Voice tracking.
- Avertissements en phrases : « La voix dépasse la fin d'intro de « B » de 2 s : le début du chant sera couvert. »

Décision : [ADR-0014](../../adr/0014-voice-tracking.fr.md).
