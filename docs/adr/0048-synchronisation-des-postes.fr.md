# ADR-0048 — Synchronisation des postes : versions par domaine en base, poussées par le WebSocket

[English](0048-synchronisation-des-postes.md) · **Français**

**Date** : 2026-11-03 · **Statut** : accepté · **Origine** : « quand j'ajoute une catégorie dans l'administration, le poste ne se met pas à
jour ». Le WebSocket ne poussait que l'état d'antenne, les incidents, les encodeurs, le silence et la santé ; la Médiathèque, les onglets de
la Programmation lisaient leurs listes à l'ouverture, puis plus jamais.

## Contexte
- Les modifications viennent de partout : administration web, API (un autre poste), génération automatique de la nuit, et la
  **ligne de commande** lancée dans le pod (`kubectl exec … radio-server category add`), c'est-à-dire **un autre processus** que celui qui
  tient le WebSocket. Un événement levé par chaque service ne couvrirait ni la ligne de commande ni les services qui s'ajouteront.
- Toutes ces écritures passent par `RadioDbContext` (EF Core), construit de plusieurs façons (`RadioDbOptions.Build`, options de tests,
  `ForConnection` pour une transaction partagée).
- Le poste peut perdre son WebSocket (réseau, redémarrage du serveur) : il doit savoir ce qui a changé pendant la coupure sans tout relire.

## Décision
- **Une table `SyncVersions` (station, domaine, version, date)**, onze domaines (`SyncDomains` : catégories, médiathèque, horloges, grille,
  séquences, règles, listes, campagnes, log, voix, réglages). Migration MariaDB ; table créée par `migrate` sur une base SQLite antérieure.
  Pas de clé étrangère : une suppression en cascade d'une station n'a pas à attendre ses versions.
- **Un intercepteur EF Core commun à tous les contextes** (`OnConfiguring` → `SyncSaveChangesInterceptor`, `SyncTransactionInterceptor`) :
  avant l'enregistrement il relève les entités ajoutées, modifiées ou supprimées et leur domaine (une ligne de log qui porte une voix compte
  aussi pour `voice` ; le seul dernier passage d'un titre ne compte pas) ; après, il résout la station (identifiants définitifs, parent suivi
  ou lu en base pour un créneau, une surcharge de règle, une réservation) et **incrémente par une requête atomique** (`ON DUPLICATE KEY
  UPDATE` / `ON CONFLICT DO UPDATE`), triée par station et domaine. La table n'est jamais écrite par le suivi d'EF : pas de boucle.
- **Une fois par domaine** : par enregistrement ; dans une transaction, à sa validation (dans la transaction, juste avant le `COMMIT`) et
  rien si elle est annulée ; dans un **lot** (`SyncBatch`, flux async) à sa fermeture : régénération d'une période (toutes les listes),
  scan de la médiathèque, migration mAirList. Les `ExecuteDelete` / `ExecuteUpdate` qui touchent un domaine le signalent
  (`SyncVersionStore.MarkChangedAsync`, suppression d'une liste). Un incrément en échec est journalisé et n'empêche jamais l'enregistrement.
- **Diffusion** (`SyncBroadcaster`, dans `WsHub`) : signal en mémoire après validation quand l'écriture vient du processus (diffusion après
  ~500 ms de regroupement), lecture de la table toutes les 2 s pour les autres processus ; message `sync` avec les domaines changés et leurs
  versions. Un poste qui se connecte reçoit les versions complètes sous le même verrou que les diffusions (ni perte ni double). Aucune
  lecture sans poste connecté. `GET S/sync` rend les versions complètes (secours).
- **Côté poste** : comparer, pas compter. Toute version différente de la version connue recharge les écrans du domaine (silencieusement,
  sélection gardée) ; un écran fermé se recharge à sa prochaine ouverture ; un éditeur qui a des modifications non enregistrées n'est jamais
  écrasé (bandeau « Modifié ailleurs · Recharger »). WebSocket coupé : `GET S/sync` toutes les 30 s ; à la reconnexion, les versions
  complètes rattrapent la coupure.
- **Contrat 1.14**, ajouts seulement : message `sync`, `GET S/sync`, et `POST S/categories` (un poste ou un outil crée une catégorie avec
  les règles de l'administration web). Un poste 1.13 ignore le message.

## Conséquences
- Toute écriture future par EF est synchronisée sans rien ajouter ; une écriture en SQL brut ou par `ExecuteUpdate` doit appeler
  `MarkChangedAsync`. Un nouveau domaine = une constante, une ligne dans l'intercepteur, une ligne de documentation.
- Une requête de plus par enregistrement qui touche un domaine (aucune pour les statistiques de diffusion), une lecture de la table toutes
  les 2 s par station tenue tant qu'un poste écoute.
- Le grain est le domaine : un poste recharge toute la liste des catégories pour une catégorie ajoutée. Les listes concernées tiennent en
  quelques requêtes ; un grain plus fin (identifiants changés) reste possible dans le même message.
- Les versions sont des compteurs par base : restaurer une base les fait reculer, et le poste recharge (il compare des différences).
