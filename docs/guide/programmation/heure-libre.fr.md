# L'heure libre

[English](heure-libre.md) · **Français**

Une **heure libre** passe **en entier** : rien n'y est coupé ni sauté, même au-delà de 60:00. C'est l'heure d'une émission longue, d'un
direct, d'une soirée spéciale : on y met ce qu'on veut, écrans pub compris (ou on les retire). L'heure suivante ne coupe pas l'émission à
son top : elle **reprend à l'instant où l'heure libre finit, calée sur l'heure**, sur ce qu'elle prévoyait à cet instant.

> [!NOTE]
> Exemple : l'heure de 20 h contient le top, une promo, un titre, une promo, puis une émission de 59:15 qui part à 20:04:05. Elle finit à
> 21:03:20. Marquée heure libre, l'émission passe en entier ; à 21:03:20, l'antenne enchaîne sur la ligne que l'heure de 21 h prévoyait à
> 21:03:20 (pas son top). Le top et ce qui était prévu entre 21:00 et 21:03:20 ne passent pas.

## Marquer une heure libre

Programmation › LOG, choisir l'heure, bouton **Heure libre** dans l'en-tête de l'heure (à droite de son titre). Une confirmation dit ce
qui va se passer :

- l'heure part à son top, puis passe en entier ; ses **heures fixes et souples internes** (un repère à :20, un écran à 15:00 pile…) sont
  **retirées** : rien de la programmation ne la coupe, ni ses événements à heure fixe (serveur à jour, voir plus bas) ;
- l'heure suivante reprendra à sa fin réelle, même si elle change, sur ce qu'elle prévoit à cet instant ; ce qu'elle prévoyait avant, top
  compris, ne passera pas.

L'heure affiche alors **HEURE LIBRE** (puce de l'en-tête, résumé « PLANIFIÉE · HEURE LIBRE · … ») et un **bandeau** dit ce qui se passera :

> Heure libre : elle dure 63:20 et passera en entier. L'heure de 21 h reprendra à 21:03:20 sur « Artiste — Titre » ; 2 lignes de 21 h ne
> passeront pas (« Top », « Jingle »).

Son conflit « heure trop longue » devient une **information** (« Heure libre : elle dure 63:20 et passera en entier. L'heure suivante
reprendra à 21:03:20… ») : ce n'est pas un défaut.

**Rendre ordinaire** (même bouton) la remet comme avant, sans confirmation ; les heures fixes retirées ne reviennent pas (« Régénérer
l'heure » retire la marque et tire l'heure entière à nouveau, avec ses repères).

### Une heure déjà chargée

Une heure **déjà chargée** dans la playlist d'antenne (vers H:45, ou plus tôt par « Charger l'heure suivante ») se marque aussi, **tant qu'elle
n'a pas commencé** : même bouton, même confirmation, qui ajoute « Elle est déjà dans la playlist d'antenne : la règle s'applique tout de suite à
ses lignes à venir ». Ses heures fixes et souples internes sont retirées dans la playlist d'antenne aussi (son top reste) ; l'heure suivante,
chargée ensuite, reprendra à sa fin. **Rendre ordinaire** marche de même. Le serveur refuse, en disant pourquoi, si l'heure a commencé : une de
ses lignes est partie, déjà engagée pour l'enchaînement, ou part dans moins de 20 secondes ; ou si l'heure suivante est déjà chargée (retirez-la
d'abord de la playlist), ou si un studio local tient l'antenne. Pendant le débordement d'une heure libre, l'heure suivante peut ainsi passer libre
à son tour, tant que sa ligne de reprise n'est pas partie : elle passe alors en entier, à la suite de l'émission.

Ce qui reste impossible :

- marquer une heure chargée qui a commencé (le bouton est grisé et dit pourquoi), ou une heure passée ;
- « Régénérer la suite » d'une heure libre, et de l'heure qui la suit tant que l'heure libre est à l'antenne (son top couperait l'émission).

## À l'antenne

- L'heure libre part à son top, comme toute heure. Ni le top ni les heures fixes de l'heure suivante ne la coupent ; ses propres heures fixes
  internes sont retirées.
- L'heure suivante est chargée comme d'habitude 15 minutes avant son heure (ou par « Charger l'heure suivante »). Si l'heure libre doit
  finir après le début de l'heure suivante, celle-ci est **calée** : la ligne prévue à l'instant de la fin part à la suite, sans attendre,
  depuis son début ; ce qui était prévu avant ne passe pas (la ligne du LOG l'écrit : « non diffusé : heure libre de 20 h jusqu'à
  21:03:20 ») et un **incident** les nomme, spots compris. Les heures fixes et souples plus loin dans l'heure restent. Un écran pub intégré
  n'est jamais coupé : si la reprise tombe dedans, il repasse en entier depuis son ouverture.
- **La fin peut changer après le chargement** : un titre ajouté ou retiré, une pause, un écran pub inséré par son événement. **En AUTO**,
  le serveur recale alors l'heure suivante : fin plus tardive, les lignes prévues avant la nouvelle reprise ne passent plus (même si l'heure
  avait gardé son top) ; fin plus tôt, les lignes qu'il avait sautées reviennent et elle reprend sur la ligne prévue à la vraie fin, ou à son
  top à l'heure si l'heure libre finit avant (le bouche-trou comble le trou devant le top). Il ne touche plus à rien dans les 20 secondes
  qui précèdent la reprise.
- **Vos retouches de l'heure suivante restent** : le serveur part de la playlist telle qu'elle est. Une ligne que vous avez retirée ne
  revient jamais (sauf si vous videz la playlist avec « Vider » puis rechargez l'heure : elle repart alors du LOG) ; une ligne déplacée ou un élément ajouté à la main garde sa place. Il ne décide que de ce qui passe autour de la reprise.
- **En ASSIST, en LIVE, en pause, quand un studio local tient l'antenne ou sur le flux de secours**, rien n'est recalé : l'heure suivante
  reste telle qu'elle a été calée (au chargement ou au dernier passage en AUTO). Le recalage reprend au retour en AUTO.
- **PLAY NEXT pendant l'émission** : l'antenne enchaîne tout de suite la ligne qui suivait, c'est-à-dire la ligne de reprise prévue à la
  fin annoncée, pas celle prévue à l'instant de l'arrêt. Juste après elle reviennent les lignes prévues à partir de l'arrêt : l'heure passe
  donc la ligne de reprise, puis celles qui la précédaient dans le LOG, puis la suite. Arrêt avant l'heure : le top revient à son heure.
  Même chose quand l'émission finit plus tôt à moins de 20 secondes de l'arrêt (ligne retirée au dernier moment) : la ligne de reprise part
  en avance, les lignes prévues à partir de la vraie fin reviennent juste après elle si elle dure encore au moins 20 secondes.
- **Jamais d'attente en silence** après une heure libre : un repère souple de l'heure suivante que l'antenne atteindrait en avance part
  tout de suite. Devant une heure fixe, le bouche-trou comble le trou, comme d'habitude.
- Une heure libre plus courte que 60 minutes ne change rien : l'heure suivante part à son top.
- Émission de 2 h : l'heure qu'elle couvre entièrement ne passe pas du tout ; l'heure d'après reprend calée sur la fin.
- Deux heures libres de suite : la seconde part à la suite de la première, en entier ; l'heure d'après reprend à la fin de la seconde.
- Un redémarrage du serveur pendant le débordement reprend l'émission là où elle en était.
- **Flux de secours** : s'il prend l'antenne pendant une heure libre (serveur arrêté), il suit la même règle : rien ne coupe l'émission au top,
  l'heure suivante reprend à sa fin sur la ligne prévue à cet instant, qu'elle ait déjà été chargée par le serveur ou non. Il ne recale rien
  ensuite (comme hors AUTO).
- **Événements à heure fixe** : un événement qui tombe pendant une heure libre (ou pendant son débordement) ne la coupe pas. Un écran pub
  « à heure fixe » passe sans heure fixe, **après la ligne à l'antenne** : pendant le débordement, c'est la fin de l'émission, donc la reprise,
  et l'heure suivante reprend après lui. Une coupure prévue par un événement (passer au suivant, fondu, arrêt, saut) n'est pas exécutée.
  Chaque fois, un **incident** le dit (« Événement « Écran PUB15 » de 20:15 pendant l'heure libre de 20 h : … »). Un bouton, un raccourci ou
  « Tirer maintenant » restent des gestes voulus : ils passent tels quels.

> [!WARNING]
> Ce qui peut encore couper une heure libre : un geste d'opérateur (PLAY NEXT, un bouton qui coupe). Une génération qui écrase l'heure (sans
> « garder les heures modifiées à la main ») la rend ordinaire. Une heure dont la suivante est déjà chargée (chargée en avance par « Charger une
> heure ») ne peut pas être marquée : retirez d'abord l'heure suivante de la playlist. Un écran pub qui ne doit pas passer dans l'heure libre se
> retire de l'heure (ci-dessous) : sinon il passe, décalé.

## Retirer un écran pub d'une heure

Pour toutes les heures planifiées, libres ou non : sur l'en-tête de l'écran (« ÉCRAN PUB H15 · 1:35 »), **Retirer de l'heure…** (ou
**Suppr** sur l'en-tête choisi, ou le menu du clic droit). La confirmation nomme l'écran et ses lignes. Après ce retrait voulu, l'heure le
note comme une information (« Écran … retiré de l'heure à la main par … »), plus comme un avertissement. L'écran est vidé **pour cette heure** dans sa liste : ses lignes quittent l'heure principale et
son événement n'insère plus rien. Les autres heures de l'écran ne changent pas. Les campagnes gardent leurs réservations : le relevé
comptera un passage de moins.

Un écran inséré par son événement (sans créneau dans l'horloge) se retire depuis sa liste : sélecteur **Liste** en haut, l'écran, l'heure,
puis « … » › **Retirer cet écran de l'heure…**.

Impossible sur une heure déjà chargée (le geste est grisé, son infobulle dit pourquoi ; retirez alors les lignes de l'écran dans la
playlist d'antenne quand elles y sont) ou un écran déjà passé. Sans réponse du serveur, le poste dit que l'écran a **peut-être** été retiré
et relit l'heure.

## Poste et serveur

Il faut un serveur à jour (contrat 1.29) : face à un serveur plus ancien, les deux gestes n'apparaissent pas. Un poste plus ancien face à un
serveur à jour ne voit pas la marque, mais lit l'information dans les conflits ; l'antenne fait la même chose.

Retirer un seul spot d'un écran, ou déplacer l'écran entier dans l'heure : voir [Les écrans pub dans l'heure](ecrans-pub.fr.md#retoucher-un-écran-depuis-lheure)
(contrat 1.34).

Marquer une heure déjà chargée, les événements qui ne coupent plus l'heure libre et le flux de secours qui la suit demandent un serveur plus
récent (contrat 1.31). Face à un serveur 1.29 à 1.30, le bouton reste grisé sur une heure chargée (« contrat 1.31 requis ») et la confirmation
prévient qu'un événement à heure fixe coupe encore l'heure libre. Le flux de secours suit la règle une fois son image mise à jour.
