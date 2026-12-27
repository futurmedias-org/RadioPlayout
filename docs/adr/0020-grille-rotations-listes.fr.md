# ADR-0020 — Grille jour × heure éditable, rotations, listes séparées, dialogue Générer

[English](0020-grille-rotations-listes.md) · **Français**

**Date** : 2026-09-21 · **Statut** : accepté

## Décision
- **Rotations** : une case de grille est identifiée par (liste, jour, heure, rotation). La rotation est une clé texte (`default`, `w1of2`… `w4of4`, `month-first`, `month-last`) résolue par `GridRotation` : la plus spécifique gagne (mensuelle > cycle de semaines > défaut), les exceptions de date restent prioritaires. Le cycle de semaines se compte depuis le lundi 1er janvier 2024 : **pas de rupture au changement d'année**. `month-first` / `month-last` = premier / dernier jour de ce nom dans le mois.
- **Listes séparées** (`LogList`) : la liste principale a l'identifiant 0 et n'est pas stockée ; les autres (écrans pub H15, H45…) sont des lignes. Horloges, cases de grille, exceptions et heures de log portent `LogListId` (0 = principale) : rien à migrer pour l'existant, index uniques étendus. Chaque liste se génère indépendamment.
- **À l'antenne**, une liste séparée est insérée par l'action **`InsertList list=PUB15 timing=Hard offset=900`** d'un événement horaire : les lignes planifiées de l'heure nominale passent en playlist (note = code de la liste), l'heure passe en état chargé et garde les identifiants de playlist (reporting publicitaire par la liste d'origine). Le chargeur automatique ne charge que la liste principale.
- **Générer** : `PreviewAsync` décrit chaque heure (existe, état, modifiée à la main, horloge que la grille donnerait, exception) ; le client classe (générer / écraser / conserver / verrouillée) selon les options avant d'écrire. Option **KeepManual** : une heure marquée `IsManuallyEdited` (toute édition la marque) n'est pas écrasée ; une régénération explicite l'efface.
- **Import / export** d'une heure : XML Radio version 1 (réimportable, heures fixes relatives au début de l'heure) et M3U étendu (`#EXT-X-RADIO-TIMING`). À l'import, résolution par identifiant puis par chemin ; un chemin inconnu devient un élément « Other » signalé.
- Client : onglet **GRILLE** dans la fenêtre Programmation (168 cases, sélection colonne / ligne / tout, affectation, couche par rotation avec la valeur par défaut en filigrane, copie de journée, exceptions), dialogue **GÉNÉRER…** (période, plage d'heures par jour, liste, options, aperçu, rapport), sélecteur de liste, navigation d'heure, compteur « n éléments · total », import / export.

## Écarté
- Une table `LogList` obligatoire avec la principale en ligne : aurait imposé une migration de données et un identifiant à résoudre partout.
- Générer les écrans pub dans le log principal : ils ont leur propre cycle d'édition et de reporting, et mAirList les sépare aussi.
- Semaines ISO pour les rotations : la semaine 53 casse l'alternance au passage d'année.

## Complément du 2026-09-22 (station pilote)
- **Le chargeur automatique ne chargeait pas que la liste principale** : les heures des écrans (`LogListId ≠ 0`) entraient en bloc dans la playlist
  et passaient à l'état chargé, si bien que l'événement `InsertList` ne trouvait plus rien (« déjà insérée »). Corrigé : filtre `LogListId == 0`, test.
- **Horizon de chargement** : l'heure suivante n'apparaît dans la playlist que **5 minutes avant son début** (`run --horizon 5`, vers H:55) au lieu
  de 2 h — demande de l'exploitant : « je ne veux pas toutes les heures affichées d'un coup ». L'antenne ne perd rien : la génération, elle, reste
  planifiée à la journée. *Porté à 15 min le 2026-09-27 (vers H:45, `--horizon 15`) pour que le top du début d'heure soit préchargé à temps :
  voir le complément de l'ADR-0011 du 2026-09-27.*
- **Charger l'heure suivante à la demande** (2026-09-24) : bouton de l'en-tête de la playlist et du clic droit ; le serveur charge la
  prochaine heure planifiée (et ce qui était dû avant elle) sans attendre H:55, en répondant « heure 15:00 chargée (41 éléments) » ou
  « aucune heure planifiée à charger : générez d'abord la programmation ». Commande `LoadNextHour`, auditée, autorisée quand un studio tient l'antenne.
- **Démarrage à froid en cours d'heure** (playlist vide, heure déjà entamée : premier lancement, base vidée) : les lignes dont la suivante aurait
  déjà dû commencer sont **sautées** (état 3 sur la ligne de log, non chargées) et l'antenne reprend sur la ligne en cours, au lieu de rejouer
  l'heure depuis son début et de décaler toute la journée. Une reprise à chaud (playlist déjà garnie) ne saute rien.
- **Écrans mAirList** : l'événement `InsertList` converti est en `timing=Normal` (l'écran part à la fin du titre en cours, comme le conteneur
  mAirList après le bloc musical) et l'horloge convertie ne pose plus de repère souple après l'écran : un repère ferait attendre en silence
  quand le bloc musical finit tôt (ADR-0032).

## Complément du 2026-09-30 — heure complète, écrans compris ; génération de toutes les listes, automatique chaque nuit

- **Constat** (serveur d'essai) : « chaque liste se génère indépendamment » a laissé les écrans `PUB15` / `PUB45` sans heures après le 23/09 (la
  fenêtre Programmation et `program generate` ne générant que la principale), et la principale pleine à 60:00 sans leur place. Détail et
  mesures dans le complément d'ADR-0011 du même jour.
- **Générer = toutes les listes, écrans d'abord.** « GÉNÉRER LA JOURNÉE » (liste principale affichée), « Toutes les listes (écrans puis
  principale) » dans le dialogue Générer (choix par défaut depuis la principale), `program generate` sans `--list`, et l'API quand un poste
  plus ancien demande la principale : chaque liste séparée dans l'ordre des listes, puis la principale. Une liste nommée (`--list PUB15`,
  écran affiché) se génère seule, et la durée des heures principales de la période est recalculée avec elle ; `--list MAIN` = la principale
  seule. Le rapport détaille chaque liste.
- **L'heure principale réserve ses écrans** : ceux que leurs événements `InsertList` inséreront dans l'heure (l'événement fait foi ; durée
  planifiée de l'heure de l'écran, sinon sa cible `TargetMs`), placés comme l'action les place (position Next : après la ligne qui suit
  celle qui joue au tir). La principale fait ≈ 57:05 avec deux écrans de 95 et 80 s, l'heure 60:00 au total. Une liste planifiée
  qu'aucun événement n'insère est signalée dans la principale (« Écran non inséré ») et n'est pas réservée. `InsertOffsetMin` reste une
  information.
- **Génération automatique chaque nuit** (03:30, J+1 à J+14, sans toucher aux heures existantes, rattrapage au démarrage, incident si
  l'horizon passe sous 7 jours ou si une génération échoue) et **verrou de génération** (une seule à la fois par station, manuelle ou
  automatique) : voir ADR-0011, décisions F et G du complément du 2026-09-30.
- **Écarté** : garder des générations par liste et « penser à générer les écrans » (c'est ce qui a cassé le serveur d'essai) ; déduire les écrans
  de la grille seule (une liste sans événement ne passe jamais à l'antenne).

## Complément du 2026-09-30 (suite) — écrans dans l'heure : créneau « Écran (liste séparée) »

- **Constat** : « quand je génère une journée, je n'ai pas les écrans pubs H15 et H45 ». Insérés par leur événement au moment où ils passent,
  les écrans restaient invisibles dans l'heure générée et dans la playlist d'antenne, alors que mAirList les montre d'avance (conteneur
  `AllFromSubPlaylist` dans le modèle d'heure).
- **Décision** : un créneau d'horloge **« Écran (liste séparée) »** (`ListInsert`, liste choisie) recopie les lignes de l'heure de l'écran à
  sa place dans l'heure principale ; les listes restent séparées (horloges, grille, campagnes, génération, édition et reporting inchangés :
  la copie suit son écran, elle ne s'édite pas dans l'heure principale). L'heure de l'écran passe à l'état **intégrée** (2), puis chargée
  (1) avec l'heure principale ; l'action `InsertList` **n'insère pas un écran intégré** (elle compte ses lignes déjà dans l'heure principale et
  rend ce nombre, sans erreur). **Les listes sans créneau Écran dans l'horloge passent par leur événement comme avant** (réservation de
  leur place, insertion à :15 / :45) ; un écran non généré au moment de la principale aussi. Détail, temps de l'heure et tests : complément
  « écrans dans l'heure » d'ADR-0011 du même jour.
- **Événements d'écran** : gardés par défaut (ils ne doublent jamais) ; à couper seulement quand toutes les horloges principales de la grille
  ont leurs créneaux Écran (`docs/guide/administration/mise-en-antenne.md`, « Heures complètes et écrans dans l'heure »).
- **Écarté** : fusionner les écrans dans la liste principale (on perdrait leur cycle propre et le remplissage par campagnes) ; un nouvel
  événement « charger l'écran à l'avance » (deux mécanismes pour la même ligne ; la copie par l'horloge dit aussi où l'écran passe).
