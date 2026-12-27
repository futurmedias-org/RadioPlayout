# Concepts et vocabulaire

[English](vocabulaire.md) · **Français**

Un mot par notion, le même dans toutes les fenêtres, en français : c'est la règle du poste. Cette page
donne les mots de l'interface et ce qu'ils recouvrent.

## Les règles d'écriture

- **Français partout**, accents compris sur les capitales (« PRÊT », « ÉCRAN »). Les termes que les animateurs disent tels quels restent :
  *playlist*, *cartwall*, *cart*, *jingle*, *voice track*, *LOG*.
- **Capitales réservées** aux états, aux modes et aux boutons d'antenne : ON AIR, PLAY NEXT, PLAY, FADE, STOP, ON, PFL, AUTO, ASSIST,
  LIVE. Tout le reste est en casse de phrase (« Enregistrer », « Supprimer définitivement »).
- **Un élément se nomme « Artiste — Titre »** (tiret cadratin), ou le titre seul s'il n'a pas d'artiste.
- **Les temps** : heure du jour « 13:21:00 », durée « 3:14 » (« 1:02:50 » au-delà d'une heure), écart « +0:12 » / « −1:30 », reste
  « −3:03 » puis « −7.9 » sous 10 s, précision au centième « 2:35.12 » réservée au cue et au mix.

## Marqueurs d'un fichier

| Notion | À l'écran | Terme technique | Lettre dans le cue |
|---|---|---|---|
| Premier instant audible | **début** | cue-in | I |
| Dernier instant utile | **fin** | cue-out | O |
| Point où le suivant démarre | **enchaînement** | segue | S |
| Fin de l'intro (on peut parler jusque-là) | **fin d'intro** ; décompte « INTRO 0:07 » sur le deck | ramp | N |
| Début de la partie finale | **outro** | outro | R |
| Passage teaser d'un titre | **extrait** (début, fin d'extrait) | hook | H / J |
| Boucle d'un tapis, point d'ancrage | **boucle**, **ancre** | loop, anchor | L / A |
| Baisse progressive | **fondu** (de sortie, d'entrée) ; le bouton d'antenne reste **FADE** | fade | F |
| Niveau perçu (EBU R128) | **sonie** (« −14 LUFS ») | loudness | — |

## Natures d'éléments

| Pastille | Nom | Remarque |
|---|---|---|
| MUS | Musique | les seuls éléments tirés par le bouche-trou et le secours |
| JIN | Jingle | habillage |
| PUB | Pub | spots, placés par les campagnes |
| INFO | Info | flashs, journaux |
| VT | Voice track | prise de voix de l'animateur, un élément comme les autres |
| TAPIS | Tapis | bed, peut boucler |
| EXTR | Extraits à venir | élément monté à la volée avec les extraits des prochains titres |
| FLUX | Flux | une URL relayée (direct extérieur) |
| CMD | Commande | une liste d'actions exécutée quand son tour vient |

Dans la médiathèque s'y ajoutent **Identifiant** et **Virgule sonore**. La couleur d'une nature est toujours portée par une pastille
libellée et un filet de 3 px, jamais seule.

## Programmation

| Mot | Ce que c'est |
|---|---|
| **LOG** | Le programme d'une journée, heure par heure, généré à l'avance. |
| **Liste** | Une liste de diffusion : la liste principale, ou une liste séparée (écran pub PUB15, PUB45). |
| **Écran** | Une liste séparée recopiée dans l'heure (« Écran pub H15 ») ; nature d'horloge « Écran (liste séparée) ». |
| **Spots** | Les pubs réservées par les campagnes, posées par le créneau « Spots (bloc pub) ». |
| **Horloge** | Le modèle d'une heure : une suite de créneaux. |
| **Créneau** | Une ligne d'horloge : titre tiré, élément fixe, bloc de séquence, repère horaire, remplissage, spots, extraits à venir, écran. |
| **Séquence musicale** | Par bloc, l'ordre des catégories à tirer en boucle (la « couleur » de l'heure). |
| **Grille** | L'affectation horloge + séquence aux 168 heures de la semaine, avec rotations et exceptions. |
| **Règles** | Les séparations (artiste, titre, fichier, album) et l'assouplissement du tirage. |
| **Générer / régénérer** | Produire les heures du LOG ; refaire une période déjà générée. |
| **Numéro de tirage** | La valeur qui rend une génération reproductible (sous « Avancé »). |
| **Heure fixe / souple** | H : part à l'heure et coupe ce qui précède ; S : attend la fin de ce qui joue, jamais avant son heure. |
| **Top** | Le début d'une heure (« top 16:00:00 »). |
| **Trou / débordement / écart** | Fin trop tôt, fin trop tard, valeur signée de la différence. |
| **À corriger · à vérifier · info** | Les trois gravités d'un conflit de programmation. |
| **Chargée** | Une heure déjà passée dans la playlist d'antenne : elle ne se régénère plus. |

## Antenne et exploitation

| Mot | Ce que c'est |
|---|---|
| **Pré-écoute** (bouton **PFL**) | L'écoute au casque, sur une sortie qui n'est jamais l'antenne. |
| **Piges** | L'enregistrement de l'antenne, un fichier MP3 par heure, sur le serveur. |
| **Historique de diffusion** | Ce qui est réellement passé (l'as-run), source des relevés de droits. |
| **Télécommande / studio local** | Le serveur joue et le poste pilote / le poste joue sur sa carte son. |
| **Verrou d'antenne** | La règle « une seule source tient l'antenne à la fois ». |
| **Bouche-trou** | La musique ajoutée par l'automation pour combler un trou avant une heure fixe. |
| **Secours** | La musique relancée par le serveur après un silence d'antenne. |
| **Prise** | Un enregistrement de voice track. |
| **Voix posée** | Une voix par-dessus un élément (« Voice track pendant… »). |
| **Baisse** | Ce qui joue sous une voix descend de quelques dB (descente, remontée). |
| **Thème** | L'apparence du poste : le thème d'origine, ou un thème sur mesure (Paramètres › Apparence et accessibilité). |
| **Console, fader, voie ON** | La console DHD RM2200D ; un fader « à l'antenne » est ouvert avec sa voie ON. |

## Comptes

| Mot | Ce que c'est |
|---|---|
| **Compte** | Une personne ; elle se connecte au poste et à l'administration web avec. |
| **Droit** | Un geste permis ou refusé, par catégorie de fonctions, pour toutes les stations ou une seule. Il n'y a pas de rôle tout fait. |
| **Super administrateur** | Un compte qui a tous les droits, partout. |

Voir [Comptes et droits](../administration/comptes-droits.fr.md).
