# Architecture

[English](architecture.md) · **Français**

Radio Playout a deux programmes : un **serveur** Linux qui tient l'antenne 24 h sur 24, et un **poste** (Windows, macOS) qui la pilote ou la joue lui-même depuis un
studio. Les deux contiennent le même moteur audio et le même moteur d'automation : quand l'antenne passe de l'un à l'autre, les règles ne changent pas.

## Vue d'ensemble

```mermaid
flowchart LR
  subgraph Poste["Poste (Avalonia)"]
    UI["Écrans et ViewModels"]
    PE["Moteur partagé"]
    CS["Carte son"]
    UI --> PE --> CS
  end
  subgraph Serveur["radio-server"]
    API["API HTTP, WebSocket, /admin"]
    SE["Moteur partagé"]
    PG["Programmation"]
    ENC["Encodeurs, piges"]
    API --> SE
    PG --> SE --> ENC
  end
  DB[("MariaDB")]
  ICE["Icecast / Shoutcast"]
  UI <-->|"REST, WebSocket"| API
  API --> DB
  PG --> DB
  SE --> DB
  ENC -->|FFmpeg| ICE
```

## Les projets

| Projet | Rôle | Dépend de |
|---|---|---|
| **`src/Shared`** | | |
| `Radio.Audio` | moteur audio : players, bus de mixage, fondus, décodage FFmpeg, prises | rien |
| `Radio.Contracts` | types échangés entre serveur et poste, catalogue des droits | rien |
| `Radio.Automation` | playlist, enchaînements, heures fixes, modes, cartoucheur, actions | `Audio`, `Contracts` |
| **`src/Server`** | | |
| `Radio.Server.Data` | entités et migrations EF Core, scan de la médiathèque | `Audio`, `Contracts` |
| `Radio.Server.Encoders` | encodeurs, envoi Icecast et Shoutcast, Stereo Tool, piges | `Audio`, `Contracts` |
| `Radio.Server.Core` | antenne d'une station, verrou, programmation, alertes, migration mAirList | `Automation`, `Data`, `Encoders` |
| `Radio.Server.Api` | API, WebSocket, administration web, hébergement des stations | `Core` |
| `Radio.Server.Host` | exécutable `radio-server` : `run` et toutes les commandes | `Data`, `Core`, `Api` |
| **`src/Client`** | | |
| `Radio.Client.Core` | client de l'API, session, réglages, cache des fichiers, studio local | `Automation` |
| `Radio.Client.NativeAudio` | WASAPI et Core Audio par miniaudio (`native/radioaudio`) | `Audio` |
| `Radio.Client.Audio` | ASIO et décodeur de secours sous Windows (NAudio) | `Audio` |
| `Radio.Client.Presentation` | ViewModels, sans framework d'interface | `Audio`, `Client.Core` |
| `Radio.Client.Desktop` | application Avalonia | `Presentation`, `NativeAudio`, `Client.Audio` |

Le poste et le serveur ne se référencent jamais l'un l'autre : ils ne partagent que `src/Shared`.

## Le moteur audio

`AudioEngine` ouvre une sortie par `IAudioBackend` et fait tourner des bus (`MixBus`) alimentés par des players. Trois contextes ne se mélangent pas :

- le **contrôle** (interface, API, automation) envoie des commandes ;
- un **décodeur par player** lit le fichier avec FFmpeg et remplit un tampon ;
- le **thread audio** mélange : ni allocation, ni verrou, ni entrée-sortie.

Le détail et les règles à respecter sont dans [`Radio.Audio/ARCHITECTURE.md`](../src/Shared/Radio.Audio/ARCHITECTURE.fr.md). Au-dessus, `AutomationEngine` décide de ce qui part et
quand.

Le serveur n'a pas de carte son : sa sortie est une horloge logicielle (`NullAudioBackend`) qui rend le bus en temps réel
([ADR-0005](adr/0005-sortie-logicielle-horloge-serveur.fr.md)).

## Le chemin du son sur le serveur

```mermaid
flowchart LR
  F["Fichiers"] -->|FFmpeg| P["Players"] --> B["Bus antenne"]
  B -->|prise| R["Routeur de signal"]
  R -->|brut| E["Encodeurs FFmpeg"]
  R --> ST["Stereo Tool (facultatif)"] -->|traité| E
  E --> I["Icecast / Shoutcast"]
  B -->|prise| L["Piges, un fichier par heure"]
  B -->|prise| S["Niveaux, détection de silence"]
```

Une prise (`BusTap`) copie le son du bus sans jamais le retarder : un encodeur bloqué ou un disque lent perd ses propres blocs, l'antenne continue. Chaque sortie
choisit le signal brut ou traité. Le [flux de secours](kubernetes.fr.md#flux-de-secours) (`radio-server secours`) tourne dans un processus à part et couvre un
redémarrage du serveur.

## Qui tient l'antenne

Une station a un seul détenteur à la fois, inscrit en base avec un bail (`AirLockService`) :

- par défaut, le **serveur** joue, et les postes le télécommandent ;
- un poste en **studio local** prend le verrou et joue sur sa carte son ; le serveur passe en veille et suit ;
- si le poste ne renouvelle plus son bail (5 secondes par défaut), le serveur reprend l'antenne ;
- prendre l'antenne à un **autre studio** demande une prise forcée, réservée à un droit et inscrite au journal.

Côté poste, `RemoteAirController` et `LocalAirController` sont les deux façons d'exécuter la même commande. Voir
[ADR-0008](adr/0008-automation-partagee-et-verrou-antenne.fr.md).

## Le poste et le serveur

- **REST** sous `/api` pour lire, modifier et commander. L'en-tête `X-Radio-Contract` porte la version du contrat.
- **WebSocket** `/ws/stations/{code}` pour l'état de l'antenne et les changements faits par les autres postes.
- Le serveur vérifie chaque droit ; le poste ne fait que griser ce qui serait refusé ([ADR-0059](adr/0059-droits-par-compte.fr.md)).
- L'**administration web** (`/admin`, pages Razor) est servie par le même processus et ne fait pas partie du contrat.

Le détail est dans [API](api.fr.md).

## La programmation

La grille affecte une horloge à chaque heure de la semaine. `LogGenerator` en tire le LOG d'une journée, avec les règles de rotation ; `LogLoader` charge les
heures à venir dans la playlist de l'antenne. Voir [Le moteur d'automation](guide/reference/automation.fr.md) et [ADR-0011](adr/0011-programmation-musicale.fr.md).

## Plusieurs stations

Un processus tient une station (`run RADIO`) ou toutes (`run --all`). Chaque station a son `StationHost` : moteur, encodeurs et piges séparés
([ADR-0049](adr/0049-hebergement-multi-stations.fr.md)).
