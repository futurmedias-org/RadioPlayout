# ADR-0028 — Masque de diffusion hebdomadaire de 168 heures par élément

[English](0028-masque-diffusion-168h.md) · **Français**

**Date** : 2026-09-22 · **Statut** : accepté · **Origine** : analyse d'une base mAirList de production

## Contexte
mAirList restreint un élément par `item_restrictions.hours`, un masque de **168 cases** (7 jours × 24 heures), plus une période de validité.
Chez nous, le dayparting était le **produit** de deux masques, heures (24 bits) × jours (7 bits) : impossible d'exprimer « le samedi
matin et le dimanche soir », ni de migrer directement les restrictions de la station pilote.

## Décision
- **Un masque de 168 caractères `'0'`/`'1'`** par élément (`MediaItem.WeekMask`, index `jour × 24 + heure`, jour = `System.DayOfWeek`,
  0 = dimanche, heure locale de la station). Null = aucune restriction. Tout à `'1'` est normalisé en null. Helpers partagés dans
  `WeekMasks` (contrat) : `IsAllowed`, `Set`, `FromLegacy`, `Normalize`, `Count`.
- **Le masque 168 h est prioritaire** sur les anciens masques heures × jours quand il existe ; les anciens champs restent lus (données
  existantes, clients antérieurs) et sont **dérivés** à l'enregistrement depuis la fiche (heures et jours où au moins une case est
  ouverte) pour rester cohérents en lecture. Aucune migration de données : un élément sans masque 168 h garde son comportement.
- **Respecté par le générateur** (`Candidate.IsAvailableAt`, filtre dur jamais assoupli) et **signalé à l'insertion manuelle** : dans
  l'éditeur de log, toute ligne hors masque ou hors période est un avertissement `ItemUnavailable` recalculé à chaque édition (jamais
  cumulé) ; dans la médiathèque, l'insertion en playlist écrit « ATTENTION : hors masque de diffusion (mar 09h, n/168 heures autorisées) »
  après la confirmation. Jamais refusé : l'opérateur décide, la trace reste.
- **Fiche de l'élément** : grille 7 × 24 cliquable (lundi en premier, clic = case, en-têtes = colonne ou ligne entière, TOUT AUTORISER,
  INVERSER), compteur « n/168 heures diffusables », en lecture seule sans le rôle Programmer.
- **CLI** : `mask <station> <id> --allow "lun,mar 6-9" --deny "all 0-5" | --set <168 × 0/1> | --clear` (affiche la grille), et
  `mask import <station> <fichier>` (lignes `id;masque168`) pour les `item_restrictions` de la station pilote au jalon 13.

## Écarté
- **Trois entiers de 64 bits** : compact mais illisible dans la base et dans les exports ; 168 caractères se lisent, se diffèrent et
  s'importent d'un `SELECT`.
- **Remplacer les anciens masques par une migration de données** : inutile (le masque 168 h prime) et risqué sur une base en production ;
  ils disparaîtront quand plus aucun lecteur ne les demandera.
- **Refuser l'insertion manuelle hors masque** : l'opérateur en direct a toujours une raison ; l'avertissement écrit suffit et l'as-run
  garde la trace.

## Conséquences
- Migration EF `WeekMask` (colonne `MediaItems.WeekMask`, 168 caractères) ; contrat compatible (`MediaDetailDto.WeekMask`,
  `MediaUpdateRequest.WeekMask` optionnels).
- `IMediaInsertTarget.LastWarning` (défaut null) ; `PlaylistInsertTarget` vérifie période et masque à l'instant de l'insertion.
- Client : `WeekCellViewModel` / `WeekRowViewModel` dans la fiche (remplacent les 24 + 7 boutons), commandes `ToggleWeekCell`,
  `ToggleWeekDay`, `ToggleWeekHour`, `AllWeek`, `InvertWeek`.

## Complément du 2026-12-01 — basculer tout un jour depuis son en-tête — côté poste

Retour d'exploitation : « cliquer sur une ligne ou une colonne pour tout passer en gris ou en vert ». La décision ci-dessus prévoyait des
en-têtes de colonne cliquables, et la commande `ToggleWeekDay` existait dans la fiche, mais le poste Avalonia affichait les noms de jours en
simple texte : seules les heures (lignes) basculaient.

- Les en-têtes « Lun » … « Dim » sont des **boutons** reliés à `ToggleWeekDay` : colonne entièrement ouverte → fermée ; sinon → entièrement
  ouverte (même règle que le bouton d'heure). Le changement s'enregistre avec la fiche, comme un clic sur une case (Enregistrer, Ctrl+S).
- **Libellé, pas la couleur seule** : chaque en-tête (`WeekDayHeaderViewModel`) porte un nom accessible et une infobulle qui disent le jour
  et l'effet du prochain clic (« Mercredi : fermer les 24 heures » / « … ouvrir … ») ; sans le droit de modifier, l'en-tête
  redevient un simple libellé (ni bouton, ni Tab, ni survol) dont l'infobulle dit « Lundi : lecture seule, votre compte ne peut pas
  modifier le masque de diffusion ».
- **Clavier** : l'en-tête se joint par Tab et bascule avec Espace ou Entrée. Couleur du texte : `Brush.Text.Muted`, celle des légendes
  (contraste déjà vérifié).
- Écarté : un glisser pour peindre une plage de cases (hors demande ; le clic par jour et par heure couvre le retour).

Tests headless `SheetWeekDayHeaderTests` (clic, clavier, lecture seule : pas de bouton, clic sans effet).
