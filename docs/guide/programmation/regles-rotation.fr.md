# Règles et tirage par pénalités

[English](regles-rotation.md) · **Français**

Les règles de rotation disent à quelle distance un même artiste, un même titre ou un même fichier peut revenir. Le générateur tire parmi
les titres les moins récemment diffusés qui respectent ces règles ; s'il n'en trouve pas, il assouplit et **l'écrit toujours** dans le
rapport.

## Les règles

| Règle | Défaut station | Exemple |
|---|---|---|
| Séparation **même artiste** | 60 min | 2 h |
| Séparation **même titre** (même artiste + titre, reprises comprises) | 180 min | 3 h |
| Séparation **même fichier** (la piste) | 180 min | 3 h |
| Séparation **même album** | 30 min | — |
| Flux d'énergie | jamais deux titres lents de suite (l'habillage intercalé ne compte pas) | |
| Fenêtre de tirage | 15 % : tirage au hasard parmi les 15 % les moins récemment diffusés | |
| Tolérance | 30 s | |
| Plafond par heure | par catégorie | |

Chaque règle se **surcharge par catégorie** : titre, artiste, fichier, album, plafond par heure, budget. Par exemple : Nouveautés artiste 4 h
et fichier 4 h, Gold fichier 5 h, jingles tout à 0.

Un titre rangé dans plusieurs catégories (contrat 1.33) garde les surcharges de sa **catégorie principale**, où qu'il soit tiré : il ne compte pas
dans le plafond par heure d'une catégorie où il n'est qu'en secondaire (voir [la médiathèque](../antenne/mediatheque.fr.md#un-titre-dans-plusieurs-catégories)).

Les filtres durs ne sont **jamais** assouplis : masque de diffusion, période de validité, durée maximale, fichier manquant, fiche hors diffusion.

## Le tirage par pénalités

Chaque séparation enfreinte coûte une pénalité **graduée** : pleine si le passage est collé, nulle à la limite de la fenêtre
(`P × (fenêtre − distance) / fenêtre`). « Deux lents de suite » coûte sa propre pénalité. Les candidats sont triés des moins pénalisés aux
plus pénalisés, puis des moins récemment diffusés, et le tirage aléatoire porte sur le début de cette liste.

| Pénalité par défaut | Valeur |
|---|---|
| Même fichier | 100 |
| Même titre | 80 |
| Même artiste | 50 |
| Même album | 20 |
| Énergie | 10 |

Le **budget** (`MaxPenalty`, par station et par catégorie) fixe ce qui est acceptable :

- **0 = règles dures** (le défaut) ;
- au-delà, un titre dont la pénalité tient dans le budget est tiré sans assouplissement, et l'écart est écrit en information
  (« Écart accepté »).

## L'assouplissement

Si aucun candidat ne passe, les règles sont tolérées par paliers, chacun **écrit** sur la ligne et dans le rapport :

1. énergie ;
2. album ;
3. artiste toléré à partir de la moitié de la fenêtre ;
4. artiste au quart et titre à la moitié ;
5. tout (le fichier n'est jamais toléré avant ce dernier palier ; jamais deux fois le même élément de suite).

Le rapport le dit en mots : « séparation artiste réduite de moitié : même artiste il y a 22 min (minimum 1 h) ». Voir
[Comprendre les conflits](conflits.fr.md).

## L'onglet RÈGLES

- **Séparations** en minutes (même artiste, même titre, même fichier, même album).
- **Tirage** : fenêtre en %, tolérance en s, flux d'énergie.
- **Assouplissement** : préréglages **Strict** (écart accepté 0) · **Équilibré** (40) · **Souple** (100), qui remettent les coûts par défaut
  sans toucher aux séparations ; valeurs détaillées repliées.
- **Surcharges par catégorie** : la valeur de la station s'affiche en gris dans chaque champ vide ; vider une ligne retire la surcharge.

## En ligne de commande

```bash
radio-server program rules RADIO --artist 120 --title 180 --track 180 --max-penalty 0
radio-server program rules RADIO --p-artist 50 --p-title 80 --p-track 100 --window 15 --tolerance 30 --slow on
radio-server program category-rules RADIO
radio-server program category-rule RADIO NOUVEAUTE --artist 240 --track 240
radio-server program category-rule RADIO JINGLE --title 0 --artist 0 --track 0 --album 0
radio-server program category-rule RADIO GOLD --clear
```

L'historique pris en compte comprend l'historique de diffusion, le log déjà planifié (avant **et** après l'heure générée) et la playlist en
attente. La migration mAirList reprend 1,3 million de lignes d'historique : la mémoire de séparation existe dès le premier jour.

Décisions : [ADR-0011](../../adr/0011-programmation-musicale.fr.md), [ADR-0027](../../adr/0027-tirage-par-penalites.fr.md).
