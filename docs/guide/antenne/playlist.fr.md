# La playlist

[English](playlist.md) · **Français**

La playlist d'antenne ne montre que l'heure en cours : ce qui est passé (grisé), la ligne à l'antenne, puis la suite. L'heure suivante
arrive vers H:45 ; les lignes jouées de l'heure précédente disparaissent d'elles-mêmes au passage de l'heure.

## L'en-tête

- **Playlist** + le résumé de l'heure : « 18 à venir · fin 18:39:02 », le badge **HEURE FIXE** (prochain point fixe) et le badge
  **ÉCART** (trou ou débordement projeté avant ce point).
- **Toute la playlist ▾** : les actions sur la liste entière :
  - **Charger l'heure suivante** : sans attendre H:45 (jamais plus loin que les deux prochaines heures ; sinon « aucune heure planifiée
    dans les deux prochaines heures ») ;
  - **Retirer les joués** : sans confirmation, l'historique de diffusion garde tout ;
  - **Vider la playlist…** : avec confirmation qui rappelle qu'en AUTO le secours prendra le relais et qu'en ASSIST /
    LIVE rien ne repart.

## Les colonnes

| Colonne | Contenu |
|---|---|
| Heure | Heure de départ projetée ; **H** = heure fixe, **S** = heure souple. |
| Type | Pastille de nature (MUS, JIN, PUB, INFO, VT, TAPIS, EXTR, FLUX, CMD). |
| Titre · artiste | Calculé sur la place restante, jamais de défilement horizontal. |
| État | ON AIR, « INTRO 0:07 » (le même décompte que le deck), MANQUANT. |
| Durée, Fin | Durée de la ligne et **heure de fin** (départ + temps d'antenne, jusqu'à l'enchaînement). |
| Intro, Catégorie | Seulement si le titre garde assez de place ; l'artiste a sa propre colonne au-delà de 560 px de liste. |

Lignes neutres avec un filet de 3 px de la couleur de la nature ; ligne à l'antenne teintée de rouge ; sélection en fond plein ; lignes
passées grisées.

## Les repères dans la liste

- **LOG MODIFIÉ** (serveur 1.35) : puce ambre dans l'en-tête d'une heure dont le LOG a été modifié depuis son chargement (dans la
  Programmation, ou par un autre poste). La playlist passe telle qu'elle était chargée : **rien ne change à l'antenne sans votre geste**. Le
  bouton **RECHARGER…** de l'en-tête (aussi dans le clic droit de la ligne et le menu HEURES) montre ce qui entre, sort, change de place ou ne
  passera pas, puis applique le LOG : ce qui joue, ce qui est préchargé et ce qui part dans les 20 secondes ne bougent pas, vos ajouts à la main
  restent après leur ligne, une ligne retirée à la main ne revient pas. Confirmation rouge quand un spot sort. Sans réponse du serveur, le poste
  dit « peut-être » et relit l'heure. Voir [Vue d'ensemble de la programmation](../programmation/vue-ensemble.fr.md).
- **Bande d'écran** : les lignes d'un écran pub sont groupées sous « ÉCRAN PUB H15 · 1:35 », dès que l'heure est chargée. Voir
  [Les écrans pub dans l'heure](../programmation/ecrans-pub.fr.md).
- **Fin de l'heure** : sous la dernière ligne de chaque heure, « Fin de l'heure 01:59:54 · top 02:00:00 », suivie de « trou de 0:45
  comblé par le bouche-trou » ou de « déborde de 0:12, coupé en fondu » ; en ambre hors de la fenêtre du top (plus de 5 s de trou, plus de
  10 s de débordement).
- **Voix posée** : sous une ligne, le badge « 🎙 voix 0:12 à 1:30 · −12 dB » ; une ligne VT avec baisse porte la puce « dessous −12 dB ».
- **Notes** : « sauté : heure fixe 21:00 » sur une ligne sautée au top, « bouche-trou avant l'heure fixe 19:00 », « secours : … ».
- **Alertes de backtiming** : « « Titre » ne démarrera pas avant l'heure fixe 21:00:00 : il sera sauté à l'heure », ou « … : inséré à la
  main, il passera juste après ».

## Les actions sur une ligne

Une seule rangée au-dessus de la liste, et les mêmes au clic droit :

| Action | Touche | Effet |
|---|---|---|
| **ON** | Ctrl+Entrée | La ligne part tout de suite (le titre en cours en fondu). Verrouillé en AUTO. |
| **PFL** | Ctrl+P | Pré-écoute au casque. |
| **Jouer ensuite** | Ctrl+N | La ligne passe en suivant. |
| **Retirer** | Suppr | Confirmation nommée : « Retirer « Stromae — Alors on danse » de la playlist ? ». |
| **Ajouter** (« + » de la barre) | Inser | Chercher un élément dans la médiathèque et l'insérer juste après la ligne choisie (en fin sans ligne choisie). |
| **Repères de cette ligne** | Ctrl+E | [Éditeur de cue](editeur-cue.fr.md) sur les repères de la ligne ; la médiathèque seulement si « Enregistrer aussi dans la médiathèque » est coché. |
| **Voice track** | Ctrl+T | [Voice track](voice-tracking.fr.md) entre cette ligne et la suivante ; clic droit : avant, après, pendant ([voice track libre](voice-track-libre.fr.md)). |
| **Enchaînement avec la suivante** | Ctrl+Maj+X | [Éditeur de mix](editeur-mix.fr.md) : la transition avec la suivante, deux formes d'onde. |
| **Recycler** | Ctrl+R | Une ligne déjà passée revient en suivant. |
| **Monter / descendre** | Ctrl+↑ / Ctrl+↓, clic droit | Déplacement à chaud d'une ligne en attente. À la souris : glisser la ligne (plus de boutons ↑ ↓ dans la barre depuis le 07/11/2026). |

Ce qui ne tient pas dans la rangée passe dans « ⋯ » avec son raccourci.

## Déplacer et insérer

- **Glisser-déposer** une ligne en attente : on l'attrape n'importe où (sauf sur un bouton), un trait montre où elle tombera (moitié haute
  d'une ligne : au-dessus, moitié basse : en dessous), défilement automatique près des bords, Échap annule, dépôt refusé au-dessus de la ligne
  à l'antenne. Un clic sans bouger reste un clic. Relié au serveur, c'est la commande `Move`, bornée à la zone en attente.
- **Ajouter un élément…** (Inser, clic droit, ou le « + » discret de la barre) : une recherche s'ouvre par-dessus l'antenne, la frappe va
  au champ, ↑ ↓ choisissent, **Entrée** ou un clic insère juste après la ligne choisie (en fin de playlist sans ligne choisie), **Échap**
  ferme. Sous la recherche, Espace et Suppr n'agissent pas sur la playlist ; FADE, STOP et les carts restent.
- **Depuis la médiathèque** : glisser un élément à la position voulue, ou Entrée (en suivant) / Maj+Entrée (en fin). Plusieurs éléments
  glissés ensemble gardent leur ordre : chacun se pose juste après le précédent, même quand le premier est recalé.
- Ces insertions sont marquées **à la main** : au passage d'une heure fixe, elles ne sont pas sautées comme les restes de l'heure
  précédente, elles passent juste après le top.

## Gestes protégés

Il n'y a pas de mode édition : on retouche la playlist pendant l'antenne, avec les mêmes gestes, et ce qui serait dangereux est refusé
**avec sa raison**, jamais en silence.

- **Une ligne qui part** (déjà engagée à l'antenne, ou départ prévu dans moins de 20 secondes) ne se retire plus, ne se déplace plus,
  et rien ne passe devant elle. Elle porte la puce **PART**. Une ligne chargée sur un deck porte **PRÊT** : elle se retire ou se déplace
  encore (affichée seulement quand le poste connaît ses decks : studio local ou démonstration) ; **SUIVANT** marque la prochaine.
- **Une ligne à heure fixe** ne se déplace pas, et « Jouer ensuite » la refuse, quand l'automation tire les heures fixes (AUTO, ou ASSIST
  si la station le veut) : c'est son heure qui décide de sa place. Une **heure souple**, seulement en AUTO. En LIVE, elles se déplacent.
  Elles se retirent toujours (sauf si elles partent).
- **Rien ne se glisse juste devant une heure fixe** qui part dans moins de 45 secondes. Une heure fixe ne protège que si l'automation la
  tirera (AUTO, une fois l'antenne lancée) : en LIVE, ou dépassée, elle ne bloque rien.
- **Un déplacement au milieu d'un écran pub** est ramené au bord de l'écran (avant lui en remontant, après lui en descendant) ; s'il
  retombe à sa place, le bandeau le dit (« reste à sa place : l'écran « … » ne se coupe pas »).
- **Une insertion n'est jamais refusée**, elle est recalée : juste après la ligne qui part, après l'écran pub au lieu de le couper,
  après une heure fixe qui part dans moins de 45 secondes. Le bandeau dit où l'élément est allé (« ajouté, placé après l'écran « … » :
  un écran ne se coupe pas »). Après une ligne déjà passée, « Ajouter un élément… » insère en suivant. **Recycler** suit la même règle :
  la copie revient en suivant, mais jamais devant la ligne qui part ni au milieu d'un écran commencé.
- Le geste grisé dit pourquoi : infobulle du bouton et du menu de la ligne ; la touche (Suppr, Ctrl+N, Ctrl+↑ ↓) écrit la raison dans le
  bandeau. Pendant un glisser, la ligne visée affiche « Dépôt refusé : … », et la raison revient dans le bandeau au lâcher.
- Relié au serveur, c'est le serveur qui décide (même règle) ; en studio local, le moteur du poste applique la même règle. En
  démonstration aussi : insertion, recyclage, « Jouer ensuite », déplacement et retrait sont jugés au moment du geste (un retrait est
  rejugé après la confirmation).
- **Un voice track** posé entre deux lignes n'est pas recalé (il annonce sa voisine) : là où une insertion serait recalée, il est
  refusé avec sa raison et la fenêtre de voice track reste ouverte. Relié au serveur, la voix refusée n'est pas posée dans la playlist.

## Rétention

- La playlist garde l'heure locale en cours : ses lignes passées (40 au plus), puis la suite. La purge tourne chaque minute, côté serveur
  comme en studio local. Jamais la ligne à l'antenne ni une ligne à venir.
- Les lignes purgées quittent aussi la base ; l'historique de diffusion reste la mémoire de ce qui est passé.

## Playlist vide

Une playlist vide affiche ce qui manque et trois actions : **Charger l'heure suivante** · **Médiathèque** · **Programmation**. En AUTO sur
le serveur, une playlist vide déclenche la reprise de secours après le délai de silence.

Décisions : [ADR-0008](../../adr/0008-automation-partagee-et-verrou-antenne.fr.md) (rétention, nettoyage),
[ADR-0011](../../adr/0011-programmation-musicale.fr.md) (heures fixes, insertion de l'heure), [ADR-0022](../../adr/0022-refonte-ui.fr.md) (refonte lot A).
