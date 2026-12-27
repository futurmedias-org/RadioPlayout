# ADR-0027 — Tirage par pénalités graduées et séparation « piste »

[English](0027-tirage-par-penalites.md) · **Français**

**Date** : 2026-09-22 · **Statut** : accepté · **Origine** : analyse d'une base mAirList de production

## Contexte
Le sélecteur de rotation (ADR-0011) appliquait des règles dures (séparations titre / artiste / album, flux d'énergie, plafond par
catégorie) et, faute de candidat, les assouplissait par paliers fixes écrits dans le rapport. mAirList raisonne autrement : chaque règle
enfreinte coûte une **pénalité**, un candidat est acceptable si le total tient dans `MaxPenalty` (0 dans la base de la station pilote, donc règles dures), et les
réglages se surchargent par dossier (Nouveauté : artiste 4 h, piste 4 h ; archives : piste 5 h ; jingles : tout à 0). mAirList distingue aussi
la séparation **piste** (même fichier) de la séparation **titre** (même artiste + titre, reprises comprises) ; chez nous la clé « élément »
suivait la fenêtre du titre.

## Décision
- **Pénalité graduée par règle.** Pour chaque séparation (piste, titre, artiste, album) avec fenêtre W et pénalité P : un passage à la
  distance d < W coûte `P × (W − d) / W` (pleine si collé, nulle à la limite) ; « deux lents de suite » coûte `EnergyPenalty`. La pénalité
  totale trie les candidats (les moins pénalisés d'abord, puis les moins récemment diffusés) et la fenêtre de tirage aléatoire porte sur ce
  début de liste. Le plafond par heure reste un filtre à part, ignoré seulement au dernier palier.
- **Budget `MaxPenalty`** (station, surchargeable par catégorie) : un candidat est éligible si sa pénalité résiduelle tient dans le budget.
  0 = règles dures (valeur par défaut, comme la station pilote). Un titre tiré avec une pénalité > 0 dans le budget est **toujours écrit** dans le rapport
  (information) et dans la note de la ligne : rien n'est masqué.
- **Les paliers d'assouplissement deviennent des tolérances par règle**, mêmes seuils que l'échelle historique : 1 énergie, 2 album,
  3 artiste tolérée à partir de la moitié de la fenêtre, 4 artiste au quart et titre à la moitié, 5 tout (la piste n'est jamais tolérée
  avant le dernier palier ; jamais deux fois le même élément de suite, quel que soit le palier). Ce qui dépasse la tolérance de chaque règle
  doit tenir dans le budget : à budget 0, le comportement est exactement celui d'avant.
- **Séparation piste distincte** : `TrackSeparationMin` (station, 180 min par défaut) et surcharge par catégorie ; la clé « élément »
  n'emprunte plus la fenêtre du titre. Une reprise (même titre, autre fichier) relève du titre seul.
- **Surcharges par catégorie complètes** : titre, artiste, piste, album, plafond par heure, budget ; une surcharge sans aucune valeur est
  retirée. Éditeur dans Programmation (onglet RÈGLES) : station + pénalités + tableau des catégories, bouton de valeurs de la station pilote
  (artiste 2 h, titre 3 h, piste 3 h, règles dures). CLI `program rules … --track --max-penalty --p-*`, `program category-rule <station>
  <CODE> --title|--artist|--track|--album|--max-per-hour|--max-penalty N|none`, `program category-rules`.
- **Pénalités par défaut** : piste 100, titre 80, artiste 50, album 20, énergie 10 — un ordre de gravité, pas une science ; elles ne jouent
  qu'avec un budget > 0 ou pour départager des candidats tous hors règles.

## Écarté
- **Pénalités plates** (mAirList) : à budget > 0 elles ne distinguent pas un artiste passé il y a 5 min d'un passé il y a 55 min ; la
  gradation donne cette information gratuitement et rend le tri des candidats pertinent.
- **Un budget total unique pour les paliers** (budget cumulé énergie + album + …) : essayé, il laisse passer un artiste trop proche dès
  que les pénalités énergie et album, non enfreintes, gonflent le budget. Les tolérances par règle évitent ce mélange.
- **Supprimer les paliers au profit du seul budget** : avec un budget 0 le générateur laisserait des trous ; les paliers restent le filet
  de sécurité, et ils sont écrits.

## Conséquences
- Migration EF `RotationPenalties` (colonnes sur `RotationRules` et `CategoryRules`) ; contrat compatible (champs optionnels avec valeurs par défaut).
- `RotationSelector` réécrit autour de `Score` / `Residual` / `Explain` ; `PickOutcome.Penalty` et `Violations` ; `LogGenerator` écrit
  les pénalités acceptées en information.
- API `GET/PUT /rules/categories` ; client `ILogStore` règles, `RulesEditorViewModel` + `RulesEditorPanel`, lancement `--rules`.
- Migration de la station pilote (jalon 13) : `program rules RADIO --artist 120 --title 180 --track 180`, `program category-rule RADIO NEW --artist 240 --track 240`,
  `program category-rule RADIO ARCHIVES --track 300`, `program category-rule RADIO JINGLE --title 0 --artist 0 --track 0 --album 0`.

## Complément du 2026-11-17 — titres dans plusieurs catégories

Un titre peut appartenir à des catégories secondaires (voir le complément du même jour d'ADR-0006). Pour le tirage par pénalités : une source
de catégorie tire aussi les titres qui y sont en secondaire ; un titre reste **un seul candidat**, ses séparations (piste, titre, artiste, album)
se calculent sur lui quelle que soit la catégorie qui le tire, et ses surcharges de catégorie (fenêtres, budget, plafond par heure) sont celles
de sa catégorie principale. Sans catégorie secondaire, le tirage est identique, graine pour graine (empreinte de log épinglée par test).
