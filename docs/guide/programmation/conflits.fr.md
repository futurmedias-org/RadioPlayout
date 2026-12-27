# Comprendre les conflits

[English](conflits.md) · **Français**

Partout où un conflit de programmation s'affiche (onglet LOG, rapport de Régénérer, ligne de commande), il dit trois choses : un libellé
qui nomme le problème, une phrase en heure du studio, et un conseil. Les chiffres techniques restent dans l'infobulle.

> [!NOTE]
> Origine : retour du directeur d'antenne, « dans la programmation, le fait de comprendre les erreurs / alertes, car on comprend rien ». Un
> conflit disait « RuleRelaxed #29 … piste à 60 min (fenêtre 180 min, pénalité 20) » ou « Trou de 2:07 avant l'heure souple 21:46:40 UTC ».

## Les trois morceaux

1. **Un libellé** court, avec sa gravité : **À CORRIGER** (l'antenne aura un problème), **À VÉRIFIER** (ça passera, moins bien que
   demandé), **INFO** (pour mémoire). Jamais de rouge : à corriger en ambre plein, à vérifier en contour ambre, info en neutre.
2. **Une phrase** écrite par le serveur : ce qui s'est passé, en **heure locale de la station** (jamais d'UTC), durées en m:ss, titres et
   sources nommés (« la catégorie GOLD »).
3. **Un conseil** (« → … ») : quoi faire et dans quel onglet.

Le **détail technique** (fenêtres, pénalités, paliers, écarts, tolérance, nature brute) est en infobulle, pour le support.

## Le catalogue

| Libellé | Ce que cela veut dire | Quoi faire |
|---|---|---|
| Aucune horloge | La grille n'a pas d'horloge pour cette heure : rien ne peut être programmé. | Affecter une horloge à cette case (GRILLE) ou poser une exception de date. |
| Aucune séquence musicale | Le créneau joue un bloc de séquence mais l'heure n'a pas de séquence. | Affecter une séquence à la case (GRILLE). |
| Catégorie vide | Le créneau tire dans une catégorie ou un dossier sans titre actif. | Ajouter des titres, ou changer la source du créneau (HORLOGES). |
| Aucun titre possible | Tous les titres de la source sont exclus à cette heure (masque, dates, durée, fichier manquant). | Élargir le masque ou les dates, ou ajouter des titres. |
| Rotation assouplie (À VÉRIFIER) | Une séparation a été réduite pour trouver un titre : « même artiste il y a 34 min (minimum 1 h) ». | Ajouter des titres ou réduire les séparations (RÈGLES) ; sinon acceptable. |
| Règles ignorées (À CORRIGER) | Aucun titre ne respectait les règles : le titre choisi repasse trop tôt. | Catégorie trop petite pour cette rotation : ajouter des titres ou alléger les règles. |
| Écart accepté (INFO) | Règle légèrement enfreinte, dans le budget de pénalité. | Rien à faire. |
| Heure trop longue | L'heure dépasse 60:00 de m:ss : le dernier titre sera coupé ou décalera l'heure suivante. | Retirer un titre ou raccourcir un remplissage. |
| Heure trop courte / Écran incomplet | Il manque m:ss pour arriver à 60:00 (ou à la durée cible de l'écran). | Ajouter un titre ou un remplissage en fin d'horloge (écran : réserver plus de spots). |
| Débordement sur un repère | Le titre avant le repère de HH:mm:ss déborde de m:ss : coupé en fondu (souple : repère décalé). | Réduire le remplissage avant ce repère, ou déplacer le repère. |
| Trou avant un repère | Rien n'est prévu pendant m:ss avant le repère de HH:mm:ss. | Ajouter un titre ou un remplissage avant le repère, ou retirer son heure. |
| Fichier manquant | L'élément est programmé mais son fichier est introuvable : l'antenne le sautera. | Rescanner la médiathèque ou remplacer l'élément. |
| Élément indisponible / Hors masque | L'élément fixe est désactivé, hors dates, hors masque ou supprimé ; à la main : passera quand même. | Choisir un autre élément, ou le réactiver. |
| Heure déjà à l'antenne / Heure conservée | Chargée dans la playlist (non régénérée) / modifiée à la main et conservée. | La modifier dans la playlist / rien à faire. |
| Modifiée à la main (INFO) | Note d'audit : ligne remplacée, ajoutée, déplacée, voice track. | Rien à faire. |
| Écran plein | Le plafond de spots de l'écran est atteint : des réservations n'ont pas été placées. | Augmenter le plafond (HORLOGES) ou déplacer la réservation (CAMPAGNES). |
| Écran non inséré (À VÉRIFIER) | Une liste d'écran est planifiée mais aucun événement ni créneau ne l'insère dans l'heure. | Ajouter un créneau « Écran (liste séparée) » à l'horloge, ou l'événement de l'écran. |
| Écran non généré / Écran vide | L'écran recopié par l'horloge n'a pas d'heure générée, ou elle est vide. | Générer toutes les listes (Régénérer…). |

## Les résumés

- Rapport de génération : « 24 heures générées, 933 éléments · 2 problèmes à corriger · 5 points à vérifier · 1,2 s », regroupé par
  libellé (« Rotation assouplie ×14 ») avec les à corriger d'abord.
- Rail des heures : « 1 à corriger », « 2 à vérifier », rien quand l'heure est propre.
- Heure de la liste principale qui **intègre un écran** (ses lignes sous « Écran pub H15 ») : elle compte aussi les conflits à corriger et à
  vérifier de l'heure de cet écran, écrits « Écran « Écran pub H15 » : … » (une condition posée dans l'horloge d'un écran, par exemple).
- Note d'une ligne : « séparation artiste réduite de moitié : même artiste il y a 34 min (minimum 1 h) » ; dans le LOG, la colonne
  devient « assoupli » sur le titre, détail en infobulle.
- Le bouton **?** ouvre l'aide des conflits sur la nature affichée.

Décision : [ADR-0011](../../adr/0011-programmation-musicale.fr.md), complément « conflits lisibles ».
