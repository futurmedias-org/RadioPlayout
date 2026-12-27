# ADR-0012 — Événements horodatés et moteur d'Actions

[English](0012-evenements-et-actions.md) · **Français**

**Statut** : accepté (2026-09-21)

**Décisions** :
- **Un seul moteur** (`Radio.Automation.Actions.ActionEngine`, partagé) pour tous les déclencheurs : heure (event scheduler),
  bouton, raccourci, GPIO, REST, début / fin d'élément, silence, démarrage, changement de mode. Les effets passent par
  `IActionHost` : le serveur headless l'implémente sur son antenne (`ServerActionHost`), le studio local l'implémentera sur
  la sienne. Le moteur ne touche jamais l'audio directement.
- **Actions typées, listes XML versionnées** (`<ActionList version="1">`) avec une syntaxe texte équivalente pour la CLI et
  l'API (`InsertMedia id=12 timing=Hard; PlayNext`). Douze actions en V1 : InsertMedia, InsertFromSource, PlayNext, Fade,
  Stop, SkipNext, Resume, SetMode, TriggerCart, StopCarts, Log, RunList (listes nommées, profondeur bornée, boucles refusées).
  Pas de scripting utilisateur (hors périmètre V1) : une action inconnue est refusée à l'enregistrement.
- **Planification en heure locale de la station** (une fois, quotidien, hebdomadaire ; masque d'heures, liste de minutes,
  seconde, plage de dates), calcul en UTC : heure inexistante sautée, heure ambiguë tirée une fois. `LeadSeconds` fait partir
  les actions avant l'heure nominale ; une insertion Hard / Soft garde **l'heure nominale** comme heure fixe (le backtiming
  fait flotter la playlist devant).
- **Jamais de double tir, jamais de rejeu tardif** : l'occurrence tirée est mémorisée (survit au rechargement des
  définitions), un événement raté de plus de 60 s est un incident et non une exécution à contretemps ; au démarrage, seul
  ce qui a été raté dans la fenêtre est rattrapé.
- **Chaque action est isolée** : une exception de l'hôte est une erreur du rapport, les actions suivantes s'exécutent, les
  listes s'exécutent une à la fois. Les erreurs remontent en incident d'antenne ; rien ne coupe le son.
- **Définitions en base** (événements, liaisons, listes), rechargées toutes les 60 s par le serveur ; import / export XML
  complet par station pour la sauvegarde et le serveur d'essai.

**Alternatives écartées** : un scheduler distinct du moteur d'actions (deux chemins pour le même effet) ; des actions en
scripts texte libres (impossibles à valider, à migrer, à afficher) ; rejouer les événements ratés (un flash info de 10 h
lancé à 10 h 12 est pire que rien) ; heure de tir = heure fixe (la playlist n'aurait pas le temps de flotter).

**Non couvert ici** : GPIO physique et REST (transport au jalon 11 ; le déclencheur et la liaison existent déjà),
détection de silence (jalon 10, appelle `OnSilence`), cartwall côté serveur (n'existe pas : action de studio).
