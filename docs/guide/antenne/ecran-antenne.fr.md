# L'écran Antenne

[English](ecran-antenne.md) · **Français**

La fenêtre d'antenne est découpée en trois bandes : l'état en haut, la playlist à gauche, les decks et le cartwall à droite, et une seule
barre d'actions en bas. Une heure de playlist tient à l'écran sans défilement.

## Ce qu'on lit d'abord

La hiérarchie est stricte, dans cet ordre :

1. **Le deck à l'antenne** : barre rouge et badge ON AIR, le **seul grand chiffre** de la fenêtre (le reste, « −3:03 », ambre sous 10 s,
   rouge sous 3 s), « fin 18:09:00 » dessous.
2. **Le deck suivant** : barre verte, badge PRÊT, durée en petit.
3. **Les alertes** : une bande ambre pleine largeur sous la bande d'état, **rien** quand il n'y en a pas.
4. **La playlist** et les decks.
5. **Le cartwall**, les outils, la barre d'état.

## Les zones

| Zone | Contenu |
|---|---|
| **Barre de titre** | De gauche à droite : la station ouverte et votre compte ; **les stations du compte** (voir [Changer de station](#changer-de-station)) ; le mode d'antenne (AUTO, ASSIST, LIVE) et **Télécommande · Studio local** ; hors de l'écran Antenne, ce qui est à l'antenne et son reste ; Détacher, la palette de commandes (Ctrl+K), la liaison au serveur, l'heure et **Se déconnecter**. Les écrans (Programmation, Médiathèque, Piges, Paramètres, Aide…) sont dans le rail à gauche. |
| **Bande d'état** | Le mode en bloc plein, la station et qui tient l'antenne, puis **TECHNIQUE OK** quand serveur, base, encodeurs, logger, traitement et console vont bien (détail en infobulle) ; sinon chaque panne écrite en ambre (SERVEUR PERDU, SESSION EXPIRÉE, BASE PERDUE, « Contribution COUPÉ », « icecast BLOQUÉ », LOGGER COUPÉ, TRAITEMENT : BYPASS / SECOURS BRUT, CONSOLE PERDUE). Lecture seule : on règle tout cela dans l'administration du serveur. Le décalage, l'horloge et la date à droite. |
| **Playlist** (gauche) | L'heure en cours : passé grisé, ligne à l'antenne, suite. Voir [La playlist](playlist.fr.md). |
| **Decks A et B** (droite) | Deux cartes de même hauteur, l'état dit par une barre de couleur et un badge. Voir [Les decks](decks.fr.md). |
| **Cartwall** (sous les decks) | Pages de jingles et effets, F1–F9, F11 et Maj+F1–F12. Voir [Le cartwall](cartwall.fr.md). |
| **Barre d'antenne** (bas) | PLAY NEXT (le seul vert, Espace) · FADE (F10) · STOP (F12) · la dernière information · AUTO / ASSIST / LIVE. |

> [!WARNING]
> En **AUTO**, PLAY NEXT, FADE et STOP de la barre, ON et le transport des decks sont désactivés (gris, avec un cadenas et la phrase
> « Désactivé en AUTO (sécurité) : passez en ASSIST (Ctrl+2) ou LIVE (Ctrl+3) »). Voir [Le verrou de transport en AUTO](verrou-auto.fr.md).

## Changer de station

Un poste relié à un compte de plusieurs stations les montre toutes dans la barre de titre, sur une seule piste. La station ouverte ressort en
relief ; **un clic** sur une autre y passe, en télécommande (rien ne change à l'antenne). Prendre ou rendre l'antenne, ou quitter une station
dont ce poste tient l'antenne, se confirme toujours ; le micro ouvert bloque le geste.

Devant chaque station, **un point dit l'état de son antenne**, et son infobulle l'écrit en toutes lettres :

| Point | État |
|---|---|
| Vert, plein | À l'antenne (pour la station ouverte : avec son mode, « À L'ANTENNE · AUTO ») |
| Bleu, anneau | Démarrage ou arrêt en cours sur le serveur |
| Ambre | Arrêtée ou en attente (anneau) ; en pause, rien à l'antenne, liaison perdue ou session expirée (station ouverte) |
| Rose, plein | En erreur sur le serveur, ou silence à l'antenne (station ouverte) |
| Gris, anneau | État inconnu (serveur plus ancien) |

L'état des autres stations est relu toutes les 30 secondes. Quand toutes ne tiennent pas dans la barre, la station ouverte reste visible et
**« +N »** ouvre la liste des autres, avec leur nom et leur état ; les libellés des boutons de droite se replient en icônes avant les stations.

### Mettre les stations dans l'ordre

L'ordre des stations est celui de **ce poste** (par exemple la station du studio en premier) :

- **glisser** une station de côté : un trait bleu montre où elle tombera ; un glisser ne change jamais de station ;
- **clic droit** sur une station : **Mettre en premier**, **Décaler à gauche**, **Décaler à droite**, **Ordre des stations…** ;
- **Paramètres › Connexion au serveur › Ordre des stations** : la liste, à glisser ou avec les flèches et **Mettre en premier**.

L'ordre est enregistré tout de suite, sur ce poste seulement (les autres postes gardent le leur). Une station ajoutée au compte plus tard se
place à la fin ; une station retirée du compte garde sa place si elle revient. L'écran de connexion suit le même ordre et propose la dernière
station ouverte sur ce poste, sinon la première de l'ordre.

## Lecture seule

Quand ce poste ne tient pas l'antenne (un autre studio la tient), toutes les commandes d'antenne sont désactivées et la bande d'état
l'écrit en ambre. L'antenne courante est toujours écrite en toutes lettres.

## Administration du serveur

**Administration du serveur…** (dans les Paramètres, ou par la palette de commandes) ouvre l'administration web du serveur dans le navigateur
par défaut, à l'adresse du serveur suivie de `/admin/` (par exemple `https://<serveur>:8443/admin/`) : sorties de diffusion, Stereo
Tool (bypass, preset, licence, interface de réglage), comptes et réglages de la station. Chacun n'y voit que ce que ses droits
ouvrent. La bande d'état continue d'afficher l'état du traitement et des sorties.

> [!NOTE]
> Serveur à certificat auto-signé : le navigateur avertit à la première visite. Acceptez-le s'il porte la même empreinte que celle de
> Paramètres › Connexion au serveur (`radio-server tls fingerprint` sur le serveur).

## Taille d'écran et thèmes

- La fenêtre fait **1280 × 720** au moins. Au-dessus, l'écran Antenne grandit avec elle, et un grand écran montre plus de lignes de playlist.
- **Détacher** ouvre l'écran courant dans une seconde fenêtre, pour un second moniteur.
- **Thèmes** : le thème d'origine, ou un thème sur mesure, appliqué à chaud depuis Paramètres › Apparence et accessibilité. Ctrl+K ouvre la palette de commandes.

## Densité de régie

L'échelle est celle d'une régie, « comme mAirList, un cran au-dessus » : texte courant 15 px, secondaire 12 px, lignes de playlist 28 px,
boutons 32 px, boutons d'antenne 48 px, temps des decks 38 px. Le critère qui la fixe : **une heure complète de playlist tient de haut en
bas sans défilement** sur l'écran de régie (1440 px de haut).

Décisions : [ADR-0022](../../adr/0022-refonte-ui.fr.md) (refonte de l'interface), [ADR-0023](../../adr/0023-carte-son-par-player.fr.md) (deux players,
barre de navigation), [ADR-0024](../../adr/0024-densite-regie.fr.md) (densité de régie).
