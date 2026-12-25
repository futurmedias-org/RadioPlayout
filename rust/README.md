# Radio Playout en Rust

Réécriture du serveur et du poste en Rust, sur la branche `rust`. La version C# de `src/` sert de référence : le portage reprend son comportement, sauf ses bugs, corrigés ici seulement et listés plus bas.

## Règles

- **Même contrat.** Mêmes routes, même JSON, même base de données, mêmes variables d'environnement, mêmes commandes. Un poste C# parle au serveur Rust, et inversement.
- **Même poste, au pixel près.** Le client Rust lit les fichiers `.axaml` de `src/Client/Radio.Client.Desktop` et les dessine avec Skia, comme Avalonia. Un écran ne se
  réécrit pas : il se charge. Les captures du client C# servent de référence.
- **Mêmes tests.** Chaque test C# est porté avec le même nom, en `snake_case`. Une brique est finie quand tous les siens passent. Un test écarté est noté ici avec sa raison.
- **Une crate par projet C#**, et un module par fichier : on retrouve le code d'origine sans chercher.
- Noms en anglais, commentaires et messages en français, comme dans le C#. Les commentaires qui expliquent une règle sont repris.
- Pas d'`unsafe` hors des appels au système et du chemin temps réel, et toujours avec un commentaire `SAFETY`.
- Le chemin temps réel de `radio-audio` n'alloue pas, ne verrouille pas et ne fait pas d'entrée-sortie.

## Avancement

| Crate | Projet C# | État |
|---|---|---|
| `radio-contracts` | `Radio.Contracts` | fait |
| `radio-audio` | `Radio.Audio` | fait |
| `radio-ui` | Avalonia (la partie utilisée par le poste) | en cours : les 34 vues s'affichent au pixel près, sans données ; restent les liaisons, la saisie et la fenêtre ([architecture](crates/radio-ui/ARCHITECTURE.md)) |
| `radio-automation` | `Radio.Automation` | fait |
| `radio-server-data` | `Radio.Server.Data` | fait |
| `radio-server-encoders` | `Radio.Server.Encoders` | fait |
| `radio-server-core` | `Radio.Server.Core` | en cours |
| `radio-server-*` | `Radio.Server.Api`, `Host` | à faire |
| `radio-client-native-audio`, `radio-client-audio` | `Radio.Client.NativeAudio`, `Radio.Client.Audio` | fait ; jamais essayé avec une vraie carte son |
| `radio-client-core` | `Radio.Client.Core` | fait, essayé avec le vrai serveur C# |
| `radio-client-presentation` | `Radio.Client.Presentation` | en cours |
| `radio-client-desktop` | `Radio.Client.Desktop` | à faire |

## Références produites par le C#

| Outil | Ce qu'il écrit |
|---|---|
| `tools/reference-contracts` | le JSON et les résultats de fonctions de `Radio.Contracts` (`crates/radio-contracts/tests/golden`), comparés octet par octet |
| `tools/reference-audio` | le mixage, les fondus et les mesures de `Radio.Audio` (`crates/radio-audio/tests/golden`), comparés échantillon par échantillon |
| `tools/reference-data` | la base (SQLite et MariaDB) remplie puis relue par le C#, et les étiquettes des fichiers audio (`crates/radio-server-data/tests/golden`) |
| `tools/reference-encoders` | requêtes Icecast / SHOUTcast, arguments FFmpeg, now-playing, piges, chaîne Stereo Tool simulée (`crates/radio-server-encoders/tests/golden`) |
| `tools/reference-client-audio` | rééchantillonnage, lecture WAV / AIFF et conversions de NAudio (`crates/radio-client-audio/tests/golden`), comparés échantillon par échantillon |
| `tools/reference-automation` | JSON, planificateurs, horaires, consoles et décisions du moteur sur 170 scénarios (`crates/radio-automation/tests/golden`) |
| `tools/reference-client-core` | plus de 280 requêtes du client C#, `client.json`, thèmes, cartoucheur et journaux (`crates/radio-client-core/tests/golden`) |
| `tools/reference-ui` | la capture et la mise en page d'un écran rendu par le vrai poste |

## Règles entre crates

- **JSON** : toujours par `radio_contracts::json`, jamais `serde_json::to_string` seul, dont les octets diffèrent (`1.0`, accents). Options : `WEB` (WebSocket, requêtes du poste), `HTTP` (réponses REST), `FILE` (fichiers de réglages), `STORED` (colonnes JSON de la base), `DEFAULT` (détails d'audit).
- **Types échangés** : déclarés avec `record!` et `wire_enum!`.
- **Dates** : `radio_contracts::DateTime`, qui garde la distinction UTC / non précisé du C# (elle décide du `Z` final).
- **Audio** : un `Arc<AudioEngine>` partagé ; chaque consommateur appelle `subscribe_events()` pour lui-même. Rendre un player par `release_player`. Durées en `radio_audio::TimeSpan` (troncature de .NET). Pas de `panic = "abort"` : le moteur isole un player fautif avec `catch_unwind`.
- **Base** : voir l'exemple et la table « EF Core → ici » en tête de `radio-server-data`. Une opération, un `db.context()`. Le bloc de `transaction!` peut être rejoué : il relit ses données. `update` et `delete` en masse n'incrémentent pas les versions de synchronisation : appeler `mark_changed`.
- **Encodeurs** : règles en tête de `radio-server-encoders`. Objets à créer dans un runtime tokio multi-thread ; `spawn_blocking` pour `AudioLogger::rotate`, `StereoToolEngine::dispose` et `SignalRouter::dispose`.
- **Son du poste** : `radio-client-native-audio` charge à l'exécution la même bibliothèque `radioaudio` que le C# (`native/radioaudio`, binaires dans `src/Client/Radio.Client.NativeAudio/runtimes`). À livrer à côté de l'exécutable, avec sa licence, et à garder quand `src/` disparaîtra.
- **Interface** : Skia est figé à la version m88, celle de SkiaSharp 2.88.9 ; une version plus récente change les bords arrondis.
- **Automation** : règles en tête de `radio-automation`. Le verrou de la playlist n'est pas réentrant ; un abonné n'arrête pas le moteur depuis un événement ; `ActionEngine` se crée dans un runtime tokio.
- **Client de studio** : règles en tête de `radio-client-core`. Un `async fn` ne fait rien avant `spawn` ; les événements arrivent sur le fil du réseau ou de l'automation. Fermer une session ne rend pas l'antenne : `can_close`, puis `release_air`. La reprise de session TLS reste coupée, sinon l'empreinte du certificat n'est plus vérifiée.

## Tests C# pas encore portés

À reprendre avec la crate dont ils dépendent.

| Test | Attend |
|---|---|
| `GridRotationTests.Resolver_prefers_month_then_week_cycle_then_default_and_exceptions_still_win` | `radio-server-core` |
| `Codec_drives_extension_content_type_and_download_name` (lignes `AircheckCatalog`) | `radio-server-core` |
| `Settings_without_the_quality_field_read_as_the_default…` (ligne `ServerSettingsStore`) | `radio-server-core` |
| `MariaDbTests` : `Two_stations…`, `Media_pages…`, `Moving_items…`, `A_condition_slot…`, `A_rewrite_by_an_old_poste…` ; `PlaylistStore`, `DurableWriter`, `MediaLibraryService`, `Scheduling/*` | `radio-server-core` |
| Reste de `RelayTests`, `OutputHealthTests`, `EncoderProfileServiceTests`, `SecoursEndToEndTests`, `AircheckArchive*Tests`, `AircheckRemoteListenTests`, `AircheckS3BoundariesTests`, `StationPathsTests` | `radio-server-core` |
| Reste de `StereoToolApiTests`, `AircheckApiTests`, `PigesS3AdminPageTests`, `AdminWebStationTests` | `radio-server-api` |
| `SessionRulesTests` : délai de revérification, désactivation, valeurs hors limites, « rester connecté » | `radio-server-api` |
| `Screen_header_text_is_the_name_in_capitals…` (lignes du modèle de vue) | `radio-client-presentation` |
| `MediaBrowser`, `MediaImport`, `Waveform`, `TimeText`, `Wording`, `Clock`, `AutoTransportLock`, `LocalAirGuard` ; parties modèle de vue de `SessionStay`, `SessionExpiry`, `StationNotHosted`, `Connect*`, `Settings`, `LiveMicrophone`, `ListenVolume` ; `The_voice_track_tab_and_the_slot_recorder…` | `radio-client-presentation` |
| `ThemeManifestTests.Every_manifest_brush_is_a_mutable_resource_of_the_application_with_its_origin_value`, `ThemeApplyTests`, `ThemeDesignerTests` | `radio-client-desktop` |

## Écarts admis avec le C#

- Un texte, une liste ou un objet obligatoire absent ou nul se lit vide, et non nul.
- Une date avec décalage (`+02:00`) est convertie en UTC, et non à l'heure de la machine.
- `1e999` est refusé au lieu d'être lu comme l'infini.
- Les fuseaux sont des noms IANA, pas des identifiants Windows.
- Un texte coupé au milieu d'un emoji perd l'emoji entier.
- Étiquettes audio : quelques durées et débits plus justes que TagLibSharp (liste dans `crates/radio-server-data/tests/tag_reader.rs`).
- Un `trustedServers` illisible dans `client.json` devient une entrée vide ; le C# s'arrête. Un texte nul y est relu et réécrit `""`.
- Un serveur HTTPS dont la clé est P-521 est refusé.

## Bugs du C# corrigés ici

| Bug du C# | Ici |
|---|---|
| Interblocage MariaDB pendant l'incrément des versions : l'erreur est avalée, l'enregistrement est annoncé mais perdu | la transaction est rejouée |
| `load()` pendant le bloc où un élément commence ou se termine : le player peut rester bloqué | le nouvel élément est gardé et partira |
| Manque de données audio : jamais signalé (`Underrun`), donc aucun incident « sous-alimentation du player » | signalé, une fois par seconde de lecture au plus |
| Résumé des rapports : titres et artistes les plus diffusés vides (`{}`) dans l'API | `{"artist","title","plays"}` et `{"artist","plays"}` |
| Titres rapprochés : exports now-playing écrits en même temps, un ancien titre peut rester affiché | exports dans l'ordre, les périmés sont sautés |
| Pige : si le fichier de l'heure ne s'ouvre pas, plus rien n'est enregistré jusqu'à l'heure suivante, sans aucun message | nouvel essai toutes les 10 s, avec un avertissement puis une ligne de reprise |
| Webhook now-playing trop lent : échec jamais journalisé | journalisé |
| Test de connexion SHOUTcast, point de montage 0 ou négatif : mauvais port essayé | même port que la diffusion |
| Titre envoyé à un encodeur arrêté : exception | ignoré |
| Processeur externe impossible à démarrer : FFmpeg reste lancé | il est arrêté |
| ASIO : après un démarrage refusé, les suivants ne font rien, sans message | nouvel essai possible |
| WASAPI : micro débranché pendant une prise, le poste se ferme ; après un premier démarrage raté, plus aucune prise | erreur rendue, nouvel essai possible |
| WASAPI : sortie débranchée, le redémarrage ne fait rien | elle redémarre |
| Fichiers AIFF : 8 bits lus à l'envers, clic à la fin, certains fichiers refusés | lus correctement |
| Fichier rééchantillonné : reste de l'ancienne position après un déplacement | reparti à neuf |
| Un fichier illisible peut faire sauter le titre chargé juste après lui, pourtant bon | l'erreur est rattachée à son propre fichier |
| Reprise sur « extraits à venir » : l'élément est perdu | rendu d'abord |
| Tapis en boucle : il s'arrête à la fin du fichier après une reprise ou un redémarrage | il continue de boucler |
| Un événement à l'horaire illisible fait disparaître tous les suivants | ils sont gardés, le mauvais est signalé |
| Cartouche en boucle dont le fichier disparaît : un incident toutes les 10 ms | un seul incident |
| Cartoucheur fermé : ses players ne sont jamais rendus | rendus |
| Prise d'antenne interrompue après l'accord du serveur : le verrou reste pris et personne ne diffuse | le verrou est rendu |
| Prise d'antenne : pendant la copie des premiers titres, le bail n'est pas renouvelé et l'antenne peut être perdue | renouvelé |
| Réponse à un battement envoyé avant la prise : lue comme « antenne reprise » par le serveur | ignorée |
| Antenne reprise par le serveur : le moteur du poste baisse le son sans jamais s'arrêter ; un arrêt différé peut couper un moteur plus récent | il s'arrête, et n'arrête que lui |
| Nouvelle connexion : l'ancienne liaison peut marquer la nouvelle déconnectée | ignorée |
| `client.json` : deux raccourcis qui ne diffèrent que par la casse, ou `detachedScreens` nul, font perdre les réglages | réglages gardés |
| Journal de diffusion ou de voix coupé par une panne de courant : la ligne suivante est perdue aussi | gardée |
| Session : ancien jeton effacé avant que le coffre soit écrit ; fichier temporaire lisible par d'autres ; jeton laissé actif après une reprise ratée | corrigé |
| Linux : si le dossier de données n'existe pas, les réglages vont dans un dossier relatif | chemin complet |
| Téléchargement partagé : celui qui l'a demandé le premier annule, et les autres échouent | il continue tant que quelqu'un attend |
| Cache audio : un fichier plus gros que la limite est effacé juste après sa copie | gardé |
| WAV au bloc `fmt ` abîmé : pas de forme d'onde | lue quand même |
| Prise de voix sur un bus plein : micro et premier player gardés | rendus |
| Cartoucheur : si la copie locale ne s'écrit pas, une lecture ou un envoi pourtant réussi échoue | simple avertissement |

## Comportements gardés, à trancher

Les changer modifierait des fichiers, ou ce que voient les auditeurs ou l'opérateur.

- **Passage à l'heure d'hiver** : `01.mp3` contient deux heures (01 h et la première 02 h), `02.mp3` seulement la seconde 02 h.
- **Modèles de titre** : `{duration}` perd les heures (1 h 01 min 05 s donne `1:05`) ; un `{title}` écrit dans un nom d'artiste est remplacé aussi.
- **ASIO** : quand le pilote demande un redémarrage (taille de tampon changée dans son panneau), la demande est acceptée puis ignorée.
- **Carte son débranchée** : rien ne prévient l'opérateur.
- **Événement manqué** : le retard toléré se compte depuis l'heure prévue, pas depuis l'heure de déclenchement.
- **« Lancer une liste »** : compté comme exécuté même si la liste n'existe pas ou est refusée.
- **Ligne « Commande » en tête de file** : après une reprise, elle est marquée « dépassé » et ne s'exécute jamais.
- **Tapis en boucle** : après un redémarrage, il n'est pas repris s'il a déjà joué plus longtemps que son fichier.
- **Webhooks rapprochés** : ils peuvent arriver dans le désordre.
- **Cache audio du poste** : deux fichiers du serveur qui ne diffèrent que par la casse partagent une copie ; un téléchargement repris ne vérifie pas que le fichier n'a pas changé.
- **Antenne rendue** : le titre en train de baisser n'est pas écrit au journal de diffusion.
- **Lot du journal de diffusion refusé par le serveur** : il bloque la file, la liaison reste « dégradée ».
- **`client.json` abîmé** : remplacé par les réglages par défaut, sans message.
- **Fichier de voix dont le nom contient `"`** : l'envoi échoue (macOS, Linux).

## Vérifier

```bash
cd rust
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Le client de studio contre un vrai serveur C# (`dotnet publish src/Server/Radio.Server.Host`), avec .NET et FFmpeg :

```bash
RADIO_CSHARP_SERVER=…/radio-server.dll cargo test -p radio-client-core --test live_server -- --ignored --test-threads=3
```
