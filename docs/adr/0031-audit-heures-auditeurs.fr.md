# ADR-0031 — Audit des heures de log et auditeurs dans l'as-run

[English](0031-audit-heures-auditeurs.md) · **Français**

**Date** : 2026-09-22 · **Statut** : accepté · **Origine** : analyse d'une base mAirList de production

## Contexte
mAirList garde pour chaque heure de log une version, l'éditeur et le poste (`playlist_info`) et, dans `playlistlog`, le nombre
d'auditeurs Icecast au début et à la fin de chaque élément : on sait qui a touché quoi, et quel titre a fait décrocher l'audience.
Chez nous, une heure ne portait qu'un drapeau « modifiée à la main » et l'as-run ne connaissait pas l'audience.

## Décision
- **Version, éditeur, poste, date sur chaque heure de log** (`LogHour.Version`, `EditedBy`, `EditedFrom`, `EditedAtUtc`) : v1 à la
  génération (éditeur = utilisateur qui a demandé la génération, sinon « génération »), +1 à chaque édition (remplacer, retirer, insérer,
  déplacer, importer) et à chaque regénération. L'API passe **le nom de l'utilisateur authentifié et l'adresse du poste** ; le CLI et
  les tests passent « opérateur » par défaut. La note d'édition écrite dans les conflits dit « par julie (studio-1) · v4 ». Le client
  affiche « v4 · julie (10.0.0.12) · 22/09 14:05 » en tête de l'heure.
- **Auditeurs au début et à la fin de chaque élément** (`AsRun.ListenersStart` / `ListenersEnd`, null = inconnu, jamais un zéro
  inventé). Le serveur relève le compteur au départ de l'élément (événement Started) et à sa fin ; un studio qui pousse son as-run
  peut les fournir aussi (`AsRunDto`). Source : **`ListenerPoller`**, sondage toutes les 15 s des serveurs de flux de la station
  (Icecast 2 `status-json.xsl`, source dont `listenurl` se termine par le point de montage ; SHOUTcast v2 `stats?json=1`, v1 `7.html`),
  somme des encodeurs actifs. Le rapport as-run (CSV générique, XML) porte deux colonnes de plus ; les formats de droits (SACEM, SABAM,
  SUISA) ne changent pas.
- **Pas d'historique des versions** : la version et le dernier éditeur suffisent pour savoir qui a touché l'heure en dernier ; les
  éditions elles-mêmes restent tracées ligne par ligne par les notes (« ajouté à la main », « remplacé », « déplacé ») et par l'as-run.

## Écarté
- **Journal complet des éditions** (table des diffs) : lourd pour un besoin d'audit occasionnel ; à ajouter si la régie le demande.
- **Compter les auditeurs dans l'encodeur lui-même** (réponse Icecast au SOURCE) : Icecast ne renvoie pas le compteur au flux
  source ; le sondage HTTP public est la seule voie sans identifiants d'administration.
- **Un auditeur par élément à la seconde près** : le sondage à 15 s suffit pour un rapport audience × titre ; un pas plus fin
  chargerait inutilement le serveur de flux.

## Conséquences
- Migration EF `HourAuditListeners` (colonnes sur `LogHours` et `AsRun`) ; contrat compatible (`LogHourDto`, `AsRunDto`,
  `AsRunReportLineDto` avec paramètres optionnels).
- `SchedulingService` : `GenerationOptions.RequestedBy / RequestedFrom`, `editedBy` / `editedFrom` sur les éditions ; `ApiServer` les
  renseigne. `StationPlayoutService.ListenerCount` ; `ListenerPoller` branché dans le service hôte.
- Client : `LogHourViewModel.AuditText`. Tests : service (versions, éditeur), rapport (colonnes CSV / XML), API (auditeurs poussés),
  lecture des trois formats de compteurs.
