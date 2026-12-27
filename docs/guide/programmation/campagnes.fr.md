# Les campagnes publicitaires

[English](campagnes.md) · **Français**

Une campagne réserve des passages d'un spot sur une période, jour × heure × écran. À la génération d'un écran, le créneau « Spots (bloc
pub) » place les spots réservés par priorité ; l'historique de diffusion donne la preuve de passage.

## Une campagne

| Champ | Sens |
|---|---|
| Nom, annonceur, notes | |
| Spot | un élément de nature Pub de la médiathèque |
| Du / au | dates locales, incluses |
| Priorité | plus grand = placé en premier |
| Active | une campagne inactive ne place rien |
| Réservations | la grille jour × heure × écran, avec un nombre de passages par écran |

Un écran est une liste séparée (PUB15, PUB45) ; une campagne peut réserver plusieurs écrans.

## Le remplissage des écrans

- Le créneau **Spots (bloc pub)** de l'horloge d'écran place les spots réservés pour cet écran, ce jour et cette heure, **par priorité
  décroissante puis par nom**, chacun autant de fois que réservé.
- Le plafond (« Au plus » du créneau) limite l'écran : le surplus est écrit dans le rapport (« Écran plein »), jamais perdu en silence.
- Aucune réservation : information, écran vide ; spot introuvable ou fichier manquant : erreur nominative.
- La **durée cible** de l'écran est portée par la liste (`--target`) : le remplissage par des comblages et les conflits de durée se
  calculent dessus. Un écran trop court est un avertissement.

## L'onglet CAMPAGNES

- La liste des campagnes en cours (les terminées sur demande), la fiche sur deux lignes.
- Une grille jour × heure avec **une colonne par écran** : clic = réserver / libérer, Maj+clic = un passage de plus, clic droit = menu.
  Chaque case écrit « +n » quand d'autres campagnes actives occupent l'écran, et prend un contour ambre quand le remplissage dépasse la durée
  cible (« 3 spots · 0:55 sur 0:45 »).
- « n passages/semaine · m sur la période », Nouvelle, Dupliquer, Supprimer, **Rapport de diffusion** en place.

## La preuve de passage

Le rapport compte les passages **réservés** sur la période (grille × jours de la campagne) et les passages **réels** du spot d'après
l'historique de diffusion, horodatés. Un spot qui passe aussi hors écran (cart, insertion à la main) est compté.

## En ligne de commande

```bash
radio-server program campaigns RADIO [--all]
radio-server program campaign add RADIO "Garage Martin" --media 512 --from 2026-10-05 --to 2026-10-18 --priority 3
radio-server program campaign book RADIO "Garage Martin" lun 7-9 --list PUB15 --count 2
radio-server program campaign unbook RADIO "Garage Martin" lun 7 --list PUB15
radio-server program campaign report RADIO "Garage Martin" --from 2026-10-05 --to 2026-10-18
radio-server program campaign import RADIO campagnes.csv   # Nom;Annonceur;spot;début;fin;priorité;liste;jours;heures[;count]
```

Décision : [ADR-0026](../../adr/0026-campagnes-publicitaires.fr.md).
