# Développement

[English](developpement.md) · **Français**

Construire Radio Playout, le lancer sur sa machine, tester et suivre les conventions du dépôt. Pour savoir où se trouve quoi, lire d'abord
l'[architecture](architecture.fr.md).

## Prérequis

- **SDK .NET 8**. Installé hors des dossiers habituels (`~/.dotnet`, par exemple), exporter aussi `DOTNET_ROOT` : les tests de Stereo Tool lancent un exécutable .NET.
- **FFmpeg** dans le `PATH`, ou son chemin dans `RADIO_FFMPEG`.
- **Docker**, seulement pour les tests MariaDB et l'image du serveur.
- Aucun compilateur C : les binaires de la bibliothèque audio native sont dans le dépôt ([les reconstruire](../native/radioaudio/README.fr.md)).

Le serveur se développe sous Linux, Windows ou macOS. Le poste se construit et se teste aussi sous Linux, mais il est destiné à Windows et macOS.

## Construire

```bash
dotnet build RadioPlayout.sln
```

Un avertissement est une erreur (`Directory.Build.props`).

## Lancer le poste

```bash
dotnet run --project src/Client/Radio.Client.Desktop -- --demo     # démonstration, sans serveur
dotnet run --project src/Client/Radio.Client.Desktop               # écran de connexion
```

| Option ou variable | Effet |
|---|---|
| `--settings-dir <dossier>` ou `RADIO_SETTINGS_DIR` | range les réglages ailleurs que dans le profil |
| `RADIO_DEMO_MEDIA` | dossier de sons pour la démonstration ; sinon, des sons synthétisés |
| `RADIO_REDUCED_MOTION=1` | sans animation |

En démonstration, l'antenne est simulée ; la pré-écoute et le cartoucheur jouent du vrai son.

## Lancer le serveur avec SQLite

Le plus rapide, sans base à installer. SQLite sert au développement et aux tests ; en production, c'est MariaDB.

```bash
export RADIO_DB_PROVIDER=sqlite RADIO_DB="Data Source=radio-dev.db" RADIO_Logging__Directory=off
alias rs='dotnet run --project src/Server/Radio.Server.Host --'

rs migrate
rs station add RADIO "Ma radio"
rs user add admin --password "un mot de passe long" --super
rs run RADIO
```

L'administration est sur `https://localhost:8443/admin` (certificat auto-signé) et l'API sur la même adresse. Pour y ajouter de la musique, voir
[Médiathèque côté serveur](guide/administration/mediatheque-serveur.fr.md). `rs` sans argument affiche toutes les commandes.

Une base SQLite est créée d'après le modèle, sans migration : après un changement de schéma, supprimer le fichier et recommencer.

## Lancer le serveur avec MariaDB

Avec Docker Compose, base et serveur ensemble :

```bash
cd deploy/docker
cp .env.example .env        # puis renseigner les mots de passe et MEDIA_DIR
docker compose up -d --build
```

Ou le serveur depuis les sources, sur une MariaDB 10.11 à soi (à partir de la 11.6.2, avec `innodb_snapshot_isolation=OFF`) :

```bash
export RADIO_DB="Server=localhost;Port=3306;Database=radio;User=radio;Password=radio"
```

## Tester

```bash
dotnet test RadioPlayout.sln
dotnet test tests/Radio.Server.Tests --filter "FullyQualifiedName~AirLock"
```

| Projet | Ce qu'il couvre |
|---|---|
| `Radio.Tests` | moteur audio, automation, encodeurs |
| `Radio.Server.Tests` | base, programmation, API, administration |
| `Radio.Integration.Tests` | serveur et poste ensemble : prise d'antenne, coupures |
| `Radio.Client.Tests` | ViewModels du poste |
| `Radio.Client.Desktop.Tests` | écrans du poste, rendus sans affichage |
| `Radio.Client.NativeAudio.Tests` | audio natif, sans carte son |

`Radio.FakeStereoTool` n'est pas une suite : c'est un faux Stereo Tool que les tests lancent.

| Variable | Effet |
|---|---|
| `RADIO_FFMPEG` | chemin de FFmpeg |
| `RADIO_TEST_MARIADB` | chaîne de connexion d'une MariaDB **jetable** pour les tests qui en ont besoin |
| `RADIO_NATIVE_AUDIO_HARDWARE=1` | essaie aussi la vraie carte son |
| `RADIO_LIVE_SERVER` | tests du poste contre un serveur lancé à part ([mode d'emploi](ux/poste-avalonia.fr.md#vérification-contre-un-vrai-serveur)) |

Sans `RADIO_TEST_MARIADB`, les tests MariaDB démarrent un conteneur `mariadb:10.11`. Sans Docker, ils sont ignorés
([ADR-0007](adr/0007-mariadb-tests-portable-ou-conteneur.fr.md)).

Quelques tests mesurent des durées et peuvent échouer sur une machine très chargée. Les relancer seuls avant de chercher un défaut.

## Avant d'ouvrir une pull request

```bash
dotnet format whitespace RadioPlayout.sln
dotnet build RadioPlayout.sln -c Release
dotnet test tests/<le projet touché> -c Release
helm lint --strict deploy/helm/radio-server     # si le chart a changé
```

La CI (`.github/workflows/ci.yml`) refait tout cela avec une vraie MariaDB, et ne lance que ce que le changement concerne (`tools/ci-scope.sh`) :

| Changement | Ce qui tourne |
|---|---|
| Documentation | liens, secrets, scripts, chart |
| Poste | en plus : construction Linux et Windows, tests du poste |
| Serveur, déploiement | en plus : construction Linux, tests du moteur et du serveur, image Docker démarrée avec Compose |
| Code partagé, solution, CI | tout |

Une seule vérification est exigée pour fusionner, « CI », qui attend toutes les autres. macOS est vérifié après la fusion (`macos.yml`), car GitHub manque souvent de
machines macOS ; pour un changement de l'audio natif ou des paquets macOS, un mainteneur le lance à la main sur la branche.

Les tests du poste sont répartis en quatre parts, deux par job. Quand l'une devient nettement plus longue que les autres, refaire les durées à partir des fichiers `.trx` du passage (artefacts `tests-client-*`) :

```bash
sh tools/ci-test-parts.sh durations *.trx > tests/Radio.Client.Desktop.Tests/ci-durees.txt
```

## Ajouter une migration

1. Modifier les entités et `RadioDbContext` dans `src/Server/Radio.Server.Data`.
2. Créer la migration, avec un nom qui dit le changement :

   ```bash
   dotnet tool restore
   dotnet ef migrations add AddExample --project src/Server/Radio.Server.Data --output-dir Migrations/MariaDb
   ```

3. Relire le fichier produit, puis lancer les tests MariaDB. `Schema_matches_the_model_after_migration` échoue si le modèle et les migrations diffèrent.

Une migration publiée ne se modifie plus : on en ajoute une autre.

## Changer l'API

Un ajout que les anciens postes peuvent ignorer augmente la version mineure du contrat (`ContractVersion`, dans `Radio.Contracts`). Les types échangés sont dans
`Radio.Contracts` et s'ajoutent à `ClientApiJson` côté poste. Décrire le changement dans [api.md](api.fr.md).

## Conventions

- **Commentaires du code** : en français, sans accents. Ils disent pourquoi, pas ce que la ligne fait.
- **Documentation, titres de pull request, commits, CI** : en anglais ; chaque page de documentation a une version française, `page.fr.md`.
- **Textes affichés** (interface, erreurs, journal) : en français, avec tous les accents, dans les mots du [vocabulaire](ux/vocabulaire.fr.md).
- **Noms** de classes, de méthodes et de tests : en anglais.
- **Thread audio** : ni allocation, ni verrou, ni entrée-sortie ([règles](../src/Shared/Radio.Audio/ARCHITECTURE.fr.md)).
- **Version** : une seule, dans `Directory.Build.props`, pour le serveur, le poste, l'image et le chart. Un tag `vX.Y.Z` la remplace.
- **Décision qui engage la suite** : écrire un [ADR](adr/README.fr.md).
- **Écran du poste** : suivre les [principes d'interface](ux/PRINCIPES.fr.md) et [le rangement du code](ux/poste-avalonia.fr.md).
