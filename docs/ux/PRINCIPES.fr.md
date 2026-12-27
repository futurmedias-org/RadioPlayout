# Principes d'interface

[English](PRINCIPES.md) · **Français**

Règles communes à tous les écrans du poste. Le [vocabulaire](vocabulaire.fr.md) tranche les mots, le [système de design](design-system.fr.md) donne les couleurs, les
tailles et les contrôles, [le poste Avalonia](poste-avalonia.fr.md) dit comment le code est rangé. Le code et les ADR citent ces règles par leur numéro (T1 à T12).

## Deux usages

- **En régie** : l'écran Antenne, sous les yeux pendant des heures. Le temps restant, le titre à l'antenne, le mode, le prochain départ et une alerte se
  lisent d'un coup d'œil ; tout le reste est secondaire.
- **En programmation** : LOG, grille, horloges, médiathèque, éditeurs. Des listes longues, lues de près.

Une seule échelle, dense, pour les deux. Le cœur de chaque écran tient à **1280 × 720** (T9).

## Ce qui passe d'abord

1. Le reste de l'élément à l'antenne et son titre.
2. Le suivant et le mode.
3. Les alertes actives, écrites ; rien quand il n'y en a pas.
4. La playlist et les decks.
5. Le cartoucheur, les outils, la bande d'état.

Rien ne bouge sur le chemin d'antenne : ni animation ni boîte de dialogue au départ, au fondu, à l'arrêt ou sur un compteur.

## Les douze règles

1. **T1, vocabulaire.** Français partout, un mot par notion, le même sur tous les écrans. Jamais de numéro d'ADR, de nom de fichier, de version de contrat
   ni de valeur du code à l'écran (`Wording.BannedOnScreen`).
2. **T2, temps.** Une seule fonction de format, `TimeText`. Heure du jour « 13:21:00 » ; durée « 3:14 » (« 1:02:50 » au-delà d'une heure, jamais « 03:14 ») ;
   écart « +0:12 » / « −1:30 » ; reste « −3:03 », avec les dixièmes sous 10 s (« −7.9 ») ; précision « 3:01.0 » réservée au cue et au mix ; unités écrites
   (« 2,8 s », « 120 ms », « 34 min »).
3. **T3, une seule action primaire par écran.** C'est celle qu'on vient y faire. Le rouge est réservé à l'antenne et au verbe d'une confirmation
   destructive ; un état normal n'est jamais rouge.
4. **T4, même squelette.** Titre et contexte en haut, corps, actions à la même place d'un écran à l'autre. Jamais deux barres d'actions empilées, jamais deux
   « Enregistrer » visibles. Une confirmation à la fermeture seulement si quelque chose serait perdu.
5. **T5, les actions près de leur objet.** Une action sur une ligne est dans la barre de la liste et au clic droit. Une barre globale ne contient que ce qui
   marche tout le temps.
6. **T6, touches.** Une touche a le même sens sur tous les écrans : `ShortcutCatalog.Meanings` dit lequel, `ShortcutCatalog.Uses` dit où, et
   `ShortcutCatalog.Contradictions()` doit rester vide. Un geste s'écrit toujours par `ShortcutCatalog.Display`, qui suit le système (« Ctrl+S », « ⌘S »).
7. **T7, confirmations.** Le titre est la question, les boutons sont les verbes, le focus est sur le choix sûr, le rouge seulement si l'action détruit :
   `ConfirmAsync(question, détail, verbe, gravité, choixSûr)`. Un élément se nomme par `TimeText.ItemLabel` (« Artiste — Titre »).
8. **T8, lire avant d'éditer.** Une liste s'affiche en lecture ; l'édition se fait dans un volet ou une ligne dépliée, avec des champs à la largeur de leur
   contenu.
9. **T9, tenir à 1280 × 720.** Les volets secondaires se replient d'abord. Un texte clé (titre à l'antenne, heure, écart) n'est jamais tronqué.
10. **T10, états écrits justement.** « À venir » n'est pas « absente ». Un champ hérité montre la valeur héritée. Un panneau vide dit ce qui manque et comment
    le remplir (`EmptyState`).
11. **T11, couleur de nature discrète.** Une pastille libellée et un filet, sur un fond de ligne neutre.
12. **T12, casse.** Casse de phrase partout, boutons compris. Majuscules réservées aux états courts (ON AIR, PRÊT), aux modes (AUTO, ASSIST, LIVE) et aux
    boutons d'antenne (PLAY NEXT, FADE, STOP). Elles s'écrivent dans le texte, aucun style ne transforme la casse.

## Couleur

Une couleur ne porte jamais seule une information : l'état est aussi écrit, ou accompagné d'une icône. Une vue n'utilise que les jetons du système de design,
jamais une couleur en dur. Les contrastes sont vérifiés par les tests.

## Erreurs

- Une erreur s'écrit à côté de ce qu'elle concerne, ou dans un bandeau. Le refus du serveur est cité tel quel.
- La dernière information (« Transition appliquée », « Élément ajouté ») passe par un bandeau qui n'interrompt rien.

## Clavier et accessibilité

- Tout est atteignable au clavier, avec un focus visible et un ordre de tabulation qui suit la lecture.
- Aucune action seulement au survol. Aucune action d'antenne derrière un double-clic ou un menu contextuel seulement.
- `AutomationProperties.Name` sur tout ce qui est actionnable sans texte visible.
