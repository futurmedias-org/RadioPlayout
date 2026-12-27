# Les écrans pub dans l'heure

[English](ecrans-pub.md) · **Français**

Les écrans pub H15 et H45 sont des listes séparées (PUB15, PUB45), générées et éditées à part, puis recopiées à leur place dans l'heure
principale par un créneau d'horloge « Écran (liste séparée) ». On les voit donc d'avance dans le LOG et dans la playlist, comme les
sous-playlists de mAirList.

## Listes séparées

- La **liste principale** (identifiant 0) porte la musique de l'heure.
- Une **liste séparée** porte un écran : `PUB15` (« Écran pub H15 », cible 1:35) et `PUB45` (cible 1:20). Elle a ses propres
  horloges, sa grille, ses heures générées et sa **durée cible**.
- Une horloge d'écran type : jingle d'ouverture → **Spots (bloc pub)** → remplissage par des comblages jusqu'à la cible → jingle de
  fermeture.

```bash
radio-server program lists RADIO
radio-server program list add RADIO PUB15 --name "Écran pub H15" --minute 15 --target 95
```

## Deux façons d'insérer un écran

| | Créneau « Écran (liste séparée) » | Événement `InsertList` |
|---|---|---|
| Où | dans l'horloge principale, à la place voulue | un événement horaire à :15 / :45 |
| Quand l'écran apparaît | dès la génération : dans le LOG et dans la playlist à l'avance | au moment de passer |
| Temps de l'heure | ses lignes sont des lignes de l'heure (60:00 au total) | la principale réserve sa place |
| Recommandé | oui | pour une horloge qui n'a pas encore son créneau |

Avec le créneau, l'heure de l'écran passe à l'état **INTÉGRÉE** : l'événement `InsertList` ne l'insère pas une seconde fois (« écran
intégré à l'heure principale : pas de seconde insertion »). Les deux mécanismes cohabitent sans jamais doubler un écran.

## Le créneau « Écran (liste séparée) »

- **Enchaîné** : l'écran suit le bloc musical, comme le conteneur `AllFromSubPlaylist` de mAirList.
- **Heure fixe** (15:00, 45:00) : l'écran part à l'heure pile et le bloc d'avant vise cette heure.
- Seulement dans une horloge de la liste principale, une fois par liste.
- Les copies **suivent leur écran** : un écran régénéré ou édité met à jour sa copie dans l'heure principale planifiée. Une ligne d'écran
  se remplace dans la liste de l'écran (sélecteur de liste) ; depuis l'heure principale, on la retire de l'écran et on déplace l'écran entier
  (ci-dessous).
- À l'écran : bande « ÉCRAN PUB H15 · 1:35 » au-dessus des lignes de l'écran (LOG et playlist), résumé « 2 écrans intégrés 02:55 ».

## Retoucher un écran depuis l'heure

Dans l'heure principale du LOG, un écran intégré est **un bloc** : son en-tête (« ÉCRAN PUB H15 · 1:35 ») et ses lignes, habillage
d'entrée et de sortie compris. On le choisit par son en-tête ou par une de ses lignes. Il faut un serveur à jour (contrat 1.34) ; face à un
serveur plus ancien, les gestes sont grisés et leur infobulle le dit.

| Geste | Sur l'en-tête de l'écran | Sur une ligne de l'écran |
|---|---|---|
| **Suppr** (ou « Retirer… ») | retire l'écran de cette heure (voir [Heure libre](heure-libre.fr.md#retirer-un-écran-pub-dune-heure)) | retire la ligne **de l'écran, pour cette heure seulement** |
| **Ctrl+↑ / Ctrl+↓** (ou « Monter l'écran », « Descendre l'écran ») | déplace l'écran entier d'un cran | déplace l'écran entier d'un cran |
| **Glisser** | l'écran entier part | l'écran entier part |

- **Retirer un spot** : la confirmation nomme le spot, l'écran, l'heure et la campagne. Seule cette heure change : les autres heures de
  l'écran, l'ordre de ses autres lignes et la campagne restent. La réservation reste : le relevé de la campagne comptera un passage de moins.
  Une note le dit dans l'heure de l'écran.
- **Le dernier spot** (la dernière ligne qui n'est pas de l'habillage : jingle, virgule, tapis…) : le poste propose d'abord de retirer
  l'écran entier (sinon il ne passerait plus que son habillage), puis le spot seul.
- **Déplacer l'écran** : un cran, c'est une ligne ordinaire, ou un autre écran entier. L'heure fixe de l'écran (15:00 pile) **reste au même
  instant** : la ligne qui prend sa place en hérite, et le statut le dit (« l'heure fixe de 13:15:00 reste au même instant : elle passe à
  … »). Si cette heure fixe couperait le titre qui la précède, le poste le dit (titre et durée coupée) et demande : **garder l'heure
  fixe** (avec la coupure) ou **la rendre souple** (choix par défaut : elle attend la fin du titre, rien n'est coupé). Si aucune ligne ordinaire
  ne peut la reprendre, l'écran la perd, le statut le dit aussi. Une retouche de l'écran dans sa liste le
  garde à sa nouvelle place.
- **Les autres lignes** sautent un écran en entier : « Monter » la ligne qui suit un écran la place avant lui. Déposée sur un écran, une ligne
  tombe avant lui (moitié haute du bloc, en-tête compris) ou après lui (moitié basse) ; le trait se pose au bord de l'écran.
- **Ce qui reste impossible** : remplacer une ligne d'écran ou réordonner les spots d'un écran depuis l'heure (dans la liste de l'écran),
  déplacer une ligne ou un écran vers une autre heure (retirez-le ici, puis insérez-le dans l'autre heure depuis le volet Médiathèque), modifier
  une heure déjà chargée (dans la playlist d'antenne). Un dépôt refusé le dit, sur la ligne visée puis dans la barre d'état.

## Générer

« Générer » produit **toutes les listes, les écrans d'abord**, puis la principale qui recopie les écrans fraîchement générés ou réserve
leur place. Un écran généré seul (`--list PUB15`) recalcule la durée des heures principales de la période. Voir
[Générer et régénérer](generation.fr.md).

## Équiper les horloges existantes

`clock screens` convertit les horloges déjà en base :

```bash
radio-server clock screens RADIO --from-mairlist --source "<connexion MySQL mAirList>" --dry-run
radio-server clock screens RADIO --from-mairlist --source "<connexion MySQL mAirList>"
radio-server program clocks RADIO
```

- Un créneau **Spots** de liste principale sans campagne, posé à 15:00 ou 45:00, devient un créneau Écran vers PUB15 / PUB45 en gardant son
  heure.
- Avec `--from-mairlist`, les horloges importées sans créneau Écran en reçoivent un, enchaîné juste après le bloc qui précédait chaque
  `AllFromSubPlaylist` d'origine.
- Une horloge déjà dotée d'un créneau Écran n'est pas touchée ; relancer ne double rien.

## Les événements d'écran

Garder les événements « Écran PUB15 » / « Écran PUB45 » **tant qu'une horloge de la grille n'a pas ses créneaux Écran** : ils ne doublent
jamais un écran intégré et insèrent ceux qui ne le sont pas. Quand toutes les horloges principales ont leurs créneaux, on peut les couper :

```bash
radio-server event add RADIO "Écran PUB15" --hourly 15 --disabled --actions "InsertList list=PUB15"
radio-server event add RADIO "Écran PUB45" --hourly 45 --disabled --actions "InsertList list=PUB45"
```

Contrôle à l'antenne : `docker compose logs radio-server | grep InsertList` doit écrire à chaque :15 et :45 « écran intégré à l'heure principale
… : pas de seconde insertion », jamais « inconnue ou sans heure planifiée ».

## Retirer un écran d'une heure

Sur l'en-tête de l'écran dans le LOG (« ÉCRAN PUB H15 · 1:35 »), **Retirer de l'heure…** (heure planifiée, serveur à jour) : l'écran est vidé
pour cette heure dans sa liste, ses lignes quittent l'heure principale et son événement n'insère plus rien ; les autres heures et les
campagnes ne changent pas (un passage de moins au relevé). Un écran inséré par son événement se retire depuis sa liste (sélecteur
**Liste**, puis « … » › **Retirer cet écran de l'heure…**). Retirer seulement ses lignes dans l'heure principale ne suffirait pas : l'écran
reviendrait par son événement. Voir [L'heure libre](heure-libre.fr.md).

Décisions : [ADR-0020](../../adr/0020-grille-rotations-listes.fr.md), [ADR-0026](../../adr/0026-campagnes-publicitaires.fr.md),
[ADR-0011](../../adr/0011-programmation-musicale.fr.md) (complément « écrans dans l'heure »), [ADR-0032](../../adr/0032-migration-mairlist.fr.md).
