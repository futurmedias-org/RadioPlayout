# Le masque de diffusion 168 h

[English](masque-168h.md) · **Français**

Chaque élément peut porter un masque de 168 cases (7 jours × 24 heures, heure locale de la station) qui dit quand il est diffusable. Le
générateur le respecte toujours ; une insertion à la main hors masque est signalée, jamais refusée.

## Ce que le masque permet

Exprimer n'importe quelle combinaison : « le samedi matin et le dimanche soir », « jamais la nuit sauf le week-end ». L'ancien dayparting
(un produit heures × jours) ne le pouvait pas. Le masque reprend directement les restrictions de mAirList (`item_restrictions`), plus une
**période de validité** (dates de début et de fin).

## Où il agit

| Où | Comportement |
|---|---|
| Générateur | **Filtre dur**, jamais assoupli : un titre hors masque n'est pas tiré. |
| Bouche-trou et secours | Respectent aussi le masque : ils tirent avec le même sélecteur que le générateur. |
| Insertion depuis la médiathèque | Passe, puis « ATTENTION : hors masque de diffusion (mar 09h, n/168 heures autorisées) ». |
| Édition du LOG | Avertissement « Élément indisponible / Hors masque » sur la ligne, recalculé à chaque édition. |

L'opérateur en direct a toujours une raison : l'avertissement suffit et l'historique garde la trace.

## L'éditer

Dans la [fiche élément](../antenne/fiche-element.fr.md), section Diffusion : grille 7 × 24 cliquable (lundi en premier), clic = une case,
en-têtes = colonne (jour) ou ligne (heure) entière, au clic ou au clavier, **Tout ouvrir**, **Inverser**, compteur « n/168 heures diffusables ». Lecture seule sans le droit
`mediatheque.modifier`.

## En ligne de commande

```bash
radio-server mask RADIO 512 --deny "all 0-5" --allow "sam,dim 22-23"   # affiche la grille
radio-server mask RADIO 512 --clear
radio-server mask RADIO 512 --set <168 caractères 0/1>
radio-server mask import RADIO restrictions.csv                        # lignes « id;masque168 »
```

Format : 168 caractères `0` / `1`, index `jour × 24 + heure`, jour 0 = dimanche. Un masque tout à 1 vaut « aucune restriction ». mAirList
compte la semaine depuis le lundi : la migration convertit.

Décision : [ADR-0028](../../adr/0028-masque-diffusion-168h.fr.md).
