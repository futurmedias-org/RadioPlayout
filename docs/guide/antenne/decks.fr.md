# Les decks A et B

[English](decks.md) · **Français**

Deux decks, comme une régie à deux players : deux cartes identiques, de même hauteur dans tous les états, dont l'état se lit à une barre de
couleur, une tuile de lettre et un badge écrit. L'automation enchaîne toujours d'un player à l'autre.

## Une carte, six états

| État | Barre et badge | Temps affiché |
|---|---|---|
| À l'antenne | rouge, **ON AIR** | le reste « −3:26 », dixièmes sous 10 s (« −7.9 »), ambre sous 10 s, rouge sous 3 s ; dessous « fin 13:47:12 » |
| Prêt | vert, **PRÊT** | la durée « 3:31 » en petit ; dessous « attend la fin du deck A » si l'autre joue |
| Pause | ambre, **PAUSE** | compteurs figés |
| Fondu | ambre, **FONDU** | le reste continue jusqu'à la fin du fondu |
| Erreur | rouge sombre, **ERREUR** | « FICHIER MANQUANT » ; le bouton LIRE QUAND MÊME est inactif |
| Vide | gris, **VIDE** | — |

Le reste à l'antenne est le seul grand chiffre de la fenêtre (38 px, police à chasse fixe, jamais de clignotement). La surface de la carte
reste neutre : l'état n'est jamais un lavis de couleur.

## Ce que montre la carte

- **Titre** (20 px), artiste, nom complet en infobulle.
- **Puces vivantes** sous le titre : la nature, la durée, **INTRO 0:07** (décompte à la seconde supérieure, seulement pendant l'intro, vers
  le prochain point d'intro 1, 2 ou 3), OUTRO, ENCHAÎNEMENT, FICHIER MANQUANT.
- **Forme d'onde** pleine largeur : la partie jouée dans une teinte éteinte, la partie restante vive, les lettres S · O · OUT aux marqueurs.
  Sans forme d'onde connue, une simple barre de progression.
- **Vumètre** à largeur constante : deux barres, vert / ambre / rouge, crête tenue 1,5 s puis qui retombe, point de saturation, graduations
  0 / −12 / −40 écrites. En télécommande, les niveaux viennent du serveur par le WebSocket (10 fois par seconde).

## Les boutons

| Deck | Boutons |
|---|---|
| À l'antenne | **PAUSE** · **FADE** (F10) · **STOP** (F12, rouge désaturé) |
| En pause | **REPRENDRE** · FADE · STOP |
| Prêt ou vide | **PLAY** · **PFL** (violet pendant l'écoute) |

- STOP et FADE d'un deck n'agissent que sur **sa** ligne (commandes `StopEntry` / `FadeEntry`), refusées si elle n'est pas à l'antenne. En
  ASSIST et LIVE, rien ne repart tout seul après un STOP.
- **Exclusivité A / B** : PLAY sur un deck est refusé tant que l'autre tient l'antenne (« attend la fin du deck A »). L'automation, elle,
  enchaîne toujours.
- **En AUTO**, PLAY, PAUSE / REPRENDRE, FADE et STOP des decks sont désactivés ([verrou de transport](verrou-auto.fr.md)).
- **Fader** (−∞ à +6 dB) : en studio local seulement, remis à 0 dB au titre suivant, masqué en télécommande.

## Une carte son par player

En studio local, Paramètres › Audio › **Player B** permet de sortir le deck B sur une autre carte son (« Comme le player A » = un seul bus
antenne). Le moteur local crée alors deux slots sur deux bus et le deck suit son slot. Le changement est pris en compte **au prochain
lancement** du poste.

Décisions : [ADR-0022](../../adr/0022-refonte-ui.fr.md) (complément « decks à hauteur fixe »), [ADR-0023](../../adr/0023-carte-son-par-player.fr.md)
(deux players exclusifs, carte son par player).
