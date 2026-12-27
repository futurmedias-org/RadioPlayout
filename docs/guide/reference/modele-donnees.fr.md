# Le modèle de données

[English](modele-donnees.md) · **Français**

Toute la vérité est dans une base MariaDB 10.11 côté serveur, décrite par EF Core 8 (`Radio.Server.Data`). Plusieurs stations partagent la
base ; la plupart des tables portent la station. SQLite sert aux tests et au développement.

## Les tables par domaine

| Domaine | Tables | Notes |
|---|---|---|
| **Stations et réglages** | `Stations`, `ServerSettings` | réglages clé / valeur à chaud : bouche-trous, secours, génération automatique, piges, secret des jetons, verrou de génération |
| **Médiathèque** | `MediaItems`, `MediaItemCategories`, `Categories`, `VirtualFolders`, `VirtualFolderItems`, `ScanRoots`, `ScanRuns` | un élément appartient à une station ; marqueurs automatiques et manuels, forme d'onde, masque 168 h, droits |
| **Antenne** | `AirLocks`, `PlaylistEntries`, `AsRun`, `Incidents` | verrou à bail, playlist vivante persistée, historique de diffusion (auditeurs compris) |
| **Programmation** | `Clocks`, `ClockSlots`, `ClockSlotBranches`, `MusicTemplates`, `MusicTemplateSlots`, `GridAssignments`, `GridExceptions`, `RotationRules`, `CategoryRules`, `LogLists`, `LogHours`, `LogEntries` | horloges, séquences, grille, règles, listes séparées, heures générées et leurs lignes |
| **Publicité** | `AdCampaigns`, `AdCampaignSlots` | campagnes et réservations jour × heure × écran |
| **Actions** | `Events`, `TriggerBindings`, `ActionLists` | événements, liaisons déclencheur → actions, listes nommées |
| **Diffusion** | `EncoderProfiles`, `NowPlayingSettings` | profils d'encodeurs, export now-playing |
| **Cartwall** | `CartwallLayouts` | disposition JSON versionnée par station |
| **Comptes** | `Users`, `UserPermissions`, `UserTotp`, `UserRecoveryCodes`, `ApiSessions`, `Audit` | comptes, droits, téléphone relié, sessions gardées ; journal d'audit |
| **Synchronisation** | `SyncVersions` | version de chaque domaine par station, poussée aux postes |
| **Exploitation** | `AlertWebhooks`, `AircheckArchive` | alertes Discord, piges envoyées sur S3 |

## Les choix qui comptent

- **Un élément par station** : le même fichier pour deux antennes donne deux éléments (marqueurs, catégories, historique indépendants). Le
  dédoublonnage par empreinte de contenu (taille + 256 Ko de début + 256 Ko de fin, SHA-256) se fait dans la station.
- **Marqueurs en base, en deux jeux** : `Auto*` (analyse) et manuels (prioritaires) ; l'effectif est calculé. Les tags du fichier ne portent
  jamais de marqueur.
- **Unicité par hachage du chemin** (`FilePathHash`, SHA-256 du chemin normalisé) : un chemin de 1 024 caractères n'est pas indexable en
  utf8mb4.
- **Recherche** : colonne `SearchText` normalisée (minuscules, sans accents) avec index FULLTEXT MariaDB ; repli `LIKE` sur SQLite.
- **Forme d'onde** dans `MediaItems.WaveformPeaks` : un octet par 20 ms, 15 Ko pour 5 minutes.
- **Listes séparées** : la liste principale a l'identifiant 0 et n'est pas stockée ; horloges, cases, exceptions et heures portent
  `LogListId`.
- **Heures de log** : copie figée des champs (comme la playlist), état (0 planifiée, 1 chargée, 2 intégrée à l'heure principale), version,
  dernier éditeur, poste, date, part des écrans (`ScreensMs`), rapport de conflits. Une ligne dépassée au démarrage à froid passe à l'état
  « sautée » sans être chargée.
- **Lignes de playlist et de log** : origine, heure de log d'origine, écran d'appartenance, voix posée et baisse (contrat 1.6).
- **Masque 168 h** : `MediaItems.WeekMask`, 168 caractères `0`/`1`, index `jour × 24 + heure` (jour 0 = dimanche), prioritaire sur les anciens
  masques heures × jours.

## Les migrations

Les migrations EF Core sont dans `src/Server/Radio.Server.Data/Migrations/MariaDb`. `radio-server migrate` les applique (idempotent) ; Compose et le chart le font
avant chaque démarrage. Un test (`Schema_matches_the_model_after_migration`) échoue si le modèle change sans migration. Pour en ajouter une, voir
[Développement](../../developpement.fr.md#ajouter-une-migration).

Décisions : [ADR-0006](../../adr/0006-schema-mediatheque-multi-stations.fr.md), [ADR-0007](../../adr/0007-mariadb-tests-portable-ou-conteneur.fr.md),
[ADR-0011](../../adr/0011-programmation-musicale.fr.md).
